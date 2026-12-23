//! Save as Administrator, the button of the banner over a file this user may not write
//! (`platform::elevate` says what the other process does and refuses).

use super::Workspace;
use crate::editor::{disk, Editor};
use gpui::{Context, Entity};
use i18n::{tr, trf};
use platform::elevate::{self, Refusal, Rights};

/// Smokes must not ask anybody: their second process has the rights of the first.
fn rights() -> Rights {
    if crate::smoke::active() {
        Rights::Own
    } else {
        Rights::Administrator
    }
}

impl Workspace {
    pub(super) fn save_as_administrator(&mut self, ed: Entity<Editor>, cx: &mut Context<Self>) {
        let Some((path, seen, new, version)) = ed.read(cx).denied_save() else { return };
        let name = ed.read(cx).title();
        self.status = trf("Waiting for administrator rights to save {file}…", &[("file", &name)]);
        let file = path.clone();
        let work = cx.background_executor().spawn(async move {
            let old = std::fs::read(&file).map_err(|_| Refusal::Io)?;
            // The editor's text is of other contents: its banner asks what to do with them.
            if disk::stamp(&file) != seen {
                return Err(Refusal::Changed);
            }
            let exe = std::env::current_exe().map_err(|_| Refusal::Io)?;
            elevate::replace(&exe, &file, &old, &new, &elevate::scratch_dir(), rights())
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(()) => {
                        ed.update(cx, |e, cx| e.saved_by_administrator(version, cx));
                        this.status = trf("{file} is saved with administrator rights", &[("file", &name)]);
                    }
                    Err(why) => {
                        if why == Refusal::Changed {
                            ed.update(cx, |e, cx| e.changed_under_save(cx));
                        }
                        let why = match why {
                            Refusal::Declined => tr("the administrator rights were not given"),
                            Refusal::Unavailable => tr("the system has no way to ask for administrator rights"),
                            Refusal::Changed => tr("it changed on disk"),
                            Refusal::NotTheFile => tr("the path leads to another file or a link"),
                            Refusal::Contents | Refusal::Usage => tr("the text to write was changed by another program"),
                            Refusal::Io => tr("it cannot be written even with administrator rights"),
                        };
                        let msg = trf("{file} is not saved: {why}. Your text is still here.", &[("file", &name), ("why", why)]);
                        this.status = msg.clone();
                        this.show_toast(msg, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
