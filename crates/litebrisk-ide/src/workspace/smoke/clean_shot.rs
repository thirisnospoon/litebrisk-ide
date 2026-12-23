//! LITEBRISK_IDE_SMOKE_CLEANSHOT=1 on a repository whose `user.name` is "Olena Koval": a file with a path, an e-mail, a token and
//! the name Git signs with; the picture of the window comes from its own drawing (the letters of the
//! file are in it), and where the four were there is only the cover's color. A click takes a
//! cover away, a drag adds one, a kind is turned off, the picture is cut to the editor, and the
//! PNG is written beside. Exits with 1 on a failure. `=hold` stays at the dialog.

use crate::clean_shot::{in_picture, Cover, What, COVER};
use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::time::Duration;

const TEXT: &str = "# Written by Olena for the picture\nhome = \"C:\\\\Users\\\\somebody\\\\notes\"\nmail = \"olena.koval@example.com\"\nTOKEN = \"ghp_1a2B3c4D5e6F7g8H9i0JkLmNoPqRsTuVwXyZ\"\nplain = 1\n";

impl Workspace {
    pub(in crate::workspace) fn clean_shot_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_CLEANSHOT").is_ok_and(|v| v == "hold");
        // The secret is shown, as a user may have done: the cover is what is tried.
        let mut s = settings::current();
        s.hide_secrets = false;
        settings::apply(&s);
        let file = self.root.join("знімок екрана.py");
        std::fs::write(&file, TEXT).expect("a file of the smoke");
        self.open_file(&file, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let mut failed = false;
            let mut check = |ok: bool, what: &str, got: String| {
                eprintln!("smoke-cleanshot: {} {what} ({got})", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            macro_rules! ws {
                ($f:expr) => {
                    this.update_in(cx, $f).expect("the window")
                };
            }
            bg.timer(Duration::from_millis(1500)).await;
            ws!(|t, window, cx| t.dispatch(keymap::Action::CleanScreenshot, window, cx));
            macro_rules! shot {
                () => {{
                    let mut got = None;
                    for _ in 0..100 {
                        bg.timer(Duration::from_millis(100)).await;
                        got = ws!(|t, _, _| t.clean_shot_for_smoke());
                        if got.is_some() {
                            break;
                        }
                    }
                    let Some((png, covers, scale)) = got else {
                        eprintln!("smoke-cleanshot: FAIL no picture: {:?}", ws!(|t, _, _| t.toast.clone()));
                        std::process::exit(1);
                    };
                    (image::load_from_memory(&png).expect("a PNG").to_rgb8(), covers, scale)
                }};
            }
            let (image, covers, scale) = shot!();
            let colors: std::collections::HashSet<_> = image.pixels().map(|p| p.0).collect();
            check(image.width() > 500 && colors.len() > 50, "the window is in the picture", format!("{:?}, {} colors", image.dimensions(), colors.len()));
            let count = |w: What| covers.iter().filter(|c| c.what == w).count();
            let counts = [What::Name, What::Path, What::Email, What::Secret].map(count);
            check(counts.iter().all(|n| *n > 0), "names, paths, e-mails and secrets are found", format!("{counts:?}"));
            if hold {
                return;
            }
            let solid = |image: &image::RgbImage, c: &Cover| {
                let [x, y, w, h] = in_picture(&c.area, scale, image.dimensions());
                (y..y + h).all(|y| (x..x + w).all(|x| image.get_pixel(x, y).0 == COVER))
            };
            check(covers.iter().all(|c| solid(&image, c)), "each is only the color of the cover", covers.len().to_string());
            let email = *covers.iter().find(|c| c.what == What::Email).expect("an e-mail");
            ws!(|t, _, cx| t.clean_shot_drag_for_smoke(email.area.center(), email.area.center(), cx));
            let (image, now, _) = shot!();
            check(!solid(&image, &email) && now.iter().filter(|c| !c.on).count() == 1, "a click takes a cover away", String::new());
            let (from, to) = (gpui::point(gpui::px(300.), gpui::px(300.)), gpui::point(gpui::px(400.), gpui::px(340.)));
            ws!(|t, _, cx| t.clean_shot_drag_for_smoke(from, to, cx));
            let (image, now, _) = shot!();
            check(now.last().is_some_and(|c| c.what == What::Own && solid(&image, c)), "a drag adds one", String::new());
            ws!(|t, window, cx| {
                t.smoke_press("tab", window, cx);
                t.smoke_press("space", window, cx);
            });
            let (image, now, _) = shot!();
            let shown = now.iter().filter(|c| c.what == What::Name && !solid(&image, c)).count();
            check(shown > 0, "names can be left in", shown.to_string());
            for _ in 0..4 {
                ws!(|t, window, cx| t.smoke_press("tab", window, cx));
            }
            ws!(|t, window, cx| t.smoke_press("space", window, cx));
            bg.timer(Duration::from_millis(500)).await;
            let whole = image.dimensions();
            let (image, ..) = shot!();
            check(image.width() < whole.0 && image.height() < whole.1, "the editor alone", format!("{:?} of {whole:?}", image.dimensions()));
            ws!(|t, window, cx| t.smoke_press("escape", window, cx));
            check(ws!(|t, _, _| t.clean_shot_for_smoke().is_none()), "Esc closes it", String::new());
            eprintln!("smoke-cleanshot: {}", if failed { "FAILED" } else { "passed" });
            if failed {
                std::process::exit(1);
            }
            ws!(|_, _, cx| cx.quit());
        })
        .detach();
    }
}
