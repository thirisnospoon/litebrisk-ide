//! LITEBRISK_IDE_SMOKE_SECRETS=1 on an empty folder (writes `.env` and `keys.txt`): Hide
//! Secrets finds the keys, keeps ordinary values, reveals a value when the caret moves into
//! it (and that value elsewhere too), and draws nothing hidden with the setting off.
//! `=hold` stays with the files open.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::time::Duration;

const KEY: &str = "sk-proj-nfsHyxwA9DOLwLA2cPg55sQstNeBoW6UsEEd4W7oBvU31uMkkE987qg";

impl Workspace {
    pub(in crate::workspace) fn secrets_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let env = self.root.join(".env");
        let _ = std::fs::write(&env, "DEBUG=True\nPORT=8000\nDATABASE_PASSWORD=Xk9fT2mQ8vLp\nAPI_KEY=your-api-key-here\n");
        let keys = self.root.join("keys.txt");
        let _ = std::fs::write(&keys, format!("{KEY}\nsame again: {KEY}\n"));
        self.open_file(&env, window, cx);
        self.open_file(&keys, window, cx);
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_SECRETS").as_deref() == Ok("hold");
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            bg.timer(Duration::from_millis(600)).await;
            let Ok(Some(ed)) = this.update(cx, |t, _| t.active_editor().cloned()) else { return };
            let st = |cx: &mut gpui::AsyncWindowContext, line| ed.read_with(cx, |e, _| e.secrets_for_smoke(line)).unwrap_or_default();
            let ok = |c: bool| if c { "ok" } else { "FAIL" };
            let a = st(cx, 0);
            eprintln!("smoke-secrets: keys.txt line 1 {a:?} -> {}", ok(a == vec![(0..KEY.len(), true)]));
            let b = st(cx, 1);
            eprintln!("smoke-secrets: keys.txt line 2 {b:?} -> {}", ok(b.len() == 1 && b[0].1));
            if hold {
                eprintln!("smoke-secrets: holding");
                return;
            }
            // The caret into the key on line 1: revealed there and on line 2 (same value).
            let _ = this.update_in(cx, |_, window, cx| ed.update(cx, |e, cx| e.select_for_smoke(5, 5, window, cx)));
            bg.timer(Duration::from_millis(500)).await;
            let (a, b) = (st(cx, 0), st(cx, 1));
            eprintln!("smoke-secrets: caret in the key -> {a:?} {b:?} {}", ok(a.iter().all(|x| !x.1) && b.iter().all(|x| !x.1)));
            let env_ed = this.update_in(cx, |t, window, cx| {
                t.open_file(&t.root.join(".env"), window, cx);
                t.active_editor().cloned()
            });
            bg.timer(Duration::from_millis(400)).await;
            if let Ok(Some(e)) = env_ed {
                let lines: Vec<_> = (0..4).map(|l| e.read_with(cx, |e, _| e.secrets_for_smoke(l)).unwrap_or_default()).collect();
                let good = lines[0].is_empty() && lines[1].is_empty() && lines[2] == vec![(18..30, true)] && lines[3].is_empty();
                eprintln!("smoke-secrets: .env {lines:?} -> {}", ok(good));
                let mut s = settings::current();
                s.hide_secrets = false;
                settings::apply(&s);
                let _ = e.update(cx, |_, cx| cx.notify());
                bg.timer(Duration::from_millis(300)).await;
                let off = e.read_with(cx, |e, _| e.secrets_for_smoke(2)).unwrap_or_default();
                eprintln!("smoke-secrets: setting off -> {off:?} {}", ok(off.iter().all(|x| !x.1)));
            }
            settings::apply(&settings::Settings::default());
            crate::editor::forget_revealed_secrets();
            eprintln!("smoke-secrets: done");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
