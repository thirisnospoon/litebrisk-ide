//! `LITEBRISK_IDE_SMOKE_CLIPLINK=1|hold|dialog` (empty folder): a link to a repository in the
//! clipboard is offered on the empty editor area, once, without its secret, and filled into
//! Get from Version Control; not while a file is open, not when switched off. The clipboard's
//! text is put back. Exits with code 1 on a failed check.

use crate::workspace::Workspace;
use gpui::{ClipboardItem, Context, Window};
use std::time::Duration;

impl Workspace {
    pub(in crate::workspace) fn clipboard_link_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_CLIPLINK").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-cliplink: {}{what}", if ok { "ok " } else { "FAIL " });
                failed |= !ok;
            };
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let kept = this.update(cx, |_, cx| cx.read_from_clipboard()).ok().flatten();
            let put_back = |cx: &mut gpui::App| cx.write_to_clipboard(kept.clone().unwrap_or_else(|| ClipboardItem::new_string(String::new())));
            // The offer after the window came to the front with `text` in the clipboard.
            let mut offer = |text: &str| {
                this.update(cx, |t, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
                    t.check_clipboard_link(cx);
                    t.clipboard_link_offered()
                })
                .ok()
                .flatten()
            };
            check(offer("just some text https://example.com/").is_none(), "other text is not offered");
            let url = offer("https://me:ghp_secret@github.com/owner/repo");
            check(url.as_deref().is_some_and(|u| u.contains("github.com/owner/repo") && !u.contains("secret") && !u.contains("me")), &format!("offered without the secret: {url:?}"));
            if mode == "hold" {
                let _ = this.update(cx, |_, cx| put_back(cx));
                return;
            }
            check(offer("https://me:ghp_secret@github.com/owner/repo").is_some(), "it stays while the clipboard has it");
            check(offer("something else").is_none(), "it goes with the clipboard");
            check(offer("https://github.com/owner/repo").is_none(), "the same link is not offered twice");

            let (url, dir, note) = this
                .update_in(cx, |t, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string("git clone https://x:tok@gitlab.com/group/sub/web-app.git\n".into()));
                    t.open_clone_dialog(window, cx);
                    let fields = t.clone_smoke_fields().map(|(u, d)| (u.read(cx).text_string(), d.read(cx).text_string())).unwrap_or_default();
                    (fields.0, fields.1, t.clone_smoke_secret_dropped())
                })
                .unwrap_or_default();
            check(url.starts_with("https://gitlab.com/group/sub/") && !url.contains("tok"), &format!("the dialog is filled in: {url}"));
            check(dir.ends_with("web-app"), &format!("with the folder: {dir}"));
            check(note, "it says that the token was left out");
            if mode == "dialog" {
                let _ = this.update(cx, |_, cx| put_back(cx));
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.smoke_press("escape", window, cx));

            let shown = this
                .update_in(cx, |t, window, cx| {
                    let file = t.root.join("a.py");
                    let _ = std::fs::write(&file, "x = 1\n");
                    t.open_file(&file, window, cx);
                    cx.write_to_clipboard(ClipboardItem::new_string("git@github.com:owner/other.git".into()));
                    t.check_clipboard_link(cx);
                    let open = t.clipboard_link_offered();
                    t.tabs.clear();
                    t.active = None;
                    let mut s = settings::current();
                    s.clipboard_links = false;
                    let _ = settings::save(&s);
                    settings::apply(&s);
                    t.check_clipboard_link(cx);
                    let off = t.clipboard_link_offered();
                    s.clipboard_links = true;
                    let _ = settings::save(&s);
                    settings::apply(&s);
                    t.check_clipboard_link(cx);
                    (open, off, t.clipboard_link_offered())
                })
                .unwrap_or_default();
            check(shown.0.is_none(), "nothing while a file is open");
            check(shown.1.is_none(), "nothing when switched off");
            check(shown.2.is_some_and(|u| u.contains("owner/other")), "the ssh form is a link too");
            let _ = this.update(cx, |_, cx| put_back(cx));
            eprintln!("smoke-cliplink: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
