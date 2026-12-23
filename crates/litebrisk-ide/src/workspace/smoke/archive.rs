//! LITEBRISK_IDE_SMOKE_ARCHIVE=1 on an empty folder: a wheel in a folder with a space and Cyrillic
//! opens as a tree; an entry opens read-only with its language's colors; names are found as one
//! types, text inside with Enter, and the line opens; one entry is written out. Then a zip with
//! `..` names and a small file that unpacks to 200 MB, an empty and a broken file, and a
//! `.tar.gz`. Exits with 1 on a failure. `=hold` stays at the tree.

use crate::archive_view::ArchiveView;
use crate::workspace::{Tab, Workspace};
use gpui::{Context, Entity, Window};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).expect("an archive of the smoke"));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, body) in files {
        w.start_file(*name, o).expect("an entry");
        w.write_all(body).expect("its bytes");
    }
    w.finish().expect("the archive");
}

impl Workspace {
    fn active_archive(&self) -> Option<Entity<ArchiveView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Archive(v)) => Some(v.clone()),
            _ => None,
        }
    }

    pub(in crate::workspace) fn archive_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_ARCHIVE").is_ok_and(|v| v == "hold");
        let dir = self.root.join("мої архіви");
        let _ = std::fs::create_dir_all(&dir);
        let wheel = dir.join("demo-1.0.whl");
        zip_of(
            &wheel,
            &[
                ("demo-1.0/demo/__init__.py", b"VERSION = '1.0'\n"),
                ("demo-1.0/demo/core.py", "import os\n\n\ndef greet():\n    return 'привіт'\n".as_bytes()),
                ("demo-1.0/demo/data.bin", b"\0\x01\x02"),
                ("demo-1.0/METADATA", b"Name: demo\nVersion: 1.0\n"),
            ],
        );
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let mut failed = false;
            let mut check = |ok: bool, what: &str, got: String| {
                eprintln!("smoke-archive: {} {what} ({got})", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            macro_rules! ws {
                ($f:expr) => {
                    this.update_in(cx, $f).expect("the window")
                };
            }
            macro_rules! open {
                ($p:expr) => {{
                    let p: PathBuf = $p;
                    ws!(|t, window, cx| t.open_file(&p, window, cx));
                    let v = ws!(|t, _, _| t.active_archive()).expect("a tab with the archive");
                    settle!(v);
                    v
                }};
            }
            macro_rules! settle {
                ($v:expr) => {
                    for _ in 0..200 {
                        bg.timer(Duration::from_millis(50)).await;
                        if !ws!(|_, _, cx| $v.read(cx).is_busy()) {
                            break;
                        }
                    }
                };
            }
            macro_rules! lines {
                ($v:expr) => {
                    ws!(|_, _, cx| $v.read(cx).lines())
                };
            }
            // Opens the row, and gives the text of the editor that comes, or the status.
            macro_rules! row {
                ($v:expr, $line:expr) => {{
                    let tabs = ws!(|t, _, cx| {
                        t.toast = None;
                        $v.update(cx, |v, cx| {
                            v.pick($line, cx);
                            v.enter(cx);
                        });
                        t.tabs.len()
                    });
                    for _ in 0..200 {
                        bg.timer(Duration::from_millis(50)).await;
                        if ws!(|t, _, _| t.tabs.len() > tabs || t.toast.is_some()) {
                            break;
                        }
                    }
                    ws!(|t, _, cx| t.active_editor().map(|e| {
                        let e = e.read(cx);
                        (e.title(), e.buffer.text(), e.buffer.read_only, e.is_python(), e.buffer.primary().head)
                    }))
                }};
            }
            let v = open!(wheel.clone());
            check(lines!(v) == ["demo-1.0/", "  demo/", "  METADATA"], "the tree, its only folder open", format!("{:?}", lines!(v)));
            ws!(|_, _, cx| v.update(cx, |v, cx| {
                v.pick("demo/", cx);
                v.enter(cx);
            }));
            check(lines!(v).len() == 6, "a folder opens", format!("{:?}", lines!(v)));
            if hold {
                return;
            }
            let got = row!(v, "core.py");
            check(
                got.as_ref().is_some_and(|g| g.0 == "core.py (demo-1.0.whl)" && g.1.contains("привіт") && g.2 && g.3),
                "an entry opens read-only",
                format!("{got:?}"),
            );
            ws!(|t, window, cx| t.smoke_type("x", window, cx));
            check(ws!(|t, _, cx| t.active_editor().is_some_and(|e| !e.read(cx).buffer.is_dirty())), "typing does nothing in it", String::new());
            ws!(|t, window, cx| {
                t.close_tab(t.active.expect("a tab"), window, cx);
                t.open_file(&wheel, window, cx);
                v.update(cx, |v, cx| v.look_for("CORE", cx));
            });
            check(lines!(v) == ["demo-1.0/demo/core.py"], "a name is found", format!("{:?}", lines!(v)));
            ws!(|_, _, cx| v.update(cx, |v, cx| {
                v.look_for("Привіт", cx);
                v.search(cx);
            }));
            settle!(v);
            let hit = "demo-1.0/demo/core.py:5: return 'привіт'";
            check(lines!(v) == [hit], "text inside is found", format!("{:?}", lines!(v)));
            let got = row!(v, hit);
            check(got.as_ref().is_some_and(|g| g.4 == 25), "the line found opens", format!("{got:?}"));
            let to = dir.join("один файл.py");
            ws!(|t, _, cx| t.write_archive_entry(wheel.clone(), 1, to.clone(), cx));
            for _ in 0..100 {
                bg.timer(Duration::from_millis(50)).await;
                if to.exists() {
                    break;
                }
            }
            check(std::fs::read_to_string(&to).is_ok_and(|t| t.ends_with("'привіт'\n")), "one entry is written out", String::new());

            let evil = dir.join("evil.zip");
            zip_of(&evil, &[("../../evil.txt", b"out"), ("bomb.txt", &vec![b'a'; 200 << 20])]);
            let v = open!(evil.clone());
            check(lines!(v) == ["../", "bomb.txt"], "a name with .. is only a name", format!("{:?}", lines!(v)));
            row!(v, "bomb.txt");
            let toast = ws!(|t, _, _| t.toast.as_ref().map(|t| t.0.clone())).unwrap_or_default();
            check(toast.contains("more than is safe"), "a bomb is not unpacked", toast);
            let out = dir.join("evil");
            check(crate::file_open::extract(&evil, &out).is_err() && !dir.parent().is_some_and(|p| p.join("evil.txt").exists()), "Extract All refuses it", String::new());

            for (name, bytes) in [("empty.zip", &b""[..]), ("broken.zip", b"PK\x03\x04 and then nothing")] {
                let _ = std::fs::write(dir.join(name), bytes);
                let v = open!(dir.join(name));
                let error = ws!(|_, _, cx| v.read(cx).error());
                check(!error.is_empty(), name, error);
            }
            let tgz = dir.join("x.tar.gz");
            let tar = if cfg!(windows) { PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default()).join("System32").join("tar.exe") } else { "tar".into() };
            // A Latin name: the program of Windows opens no other.
            let _ = std::fs::write(dir.join("one file.py"), "x = 1\n");
            let made = platform::process::command(tar).current_dir(&dir).args(["-czf", "x.tar.gz", "one file.py"]).status();
            check(made.is_ok_and(|s| s.success()), "a .tar.gz of the system", String::new());
            let v = open!(tgz);
            check(lines!(v) == ["one file.py"], "the .tar.gz as a tree", format!("{:?}", lines!(v)));
            eprintln!("smoke-archive: {}", if failed { "FAILED" } else { "passed" });
            if failed {
                std::process::exit(1);
            }
            ws!(|_, _, cx| cx.quit());
        })
        .detach();
    }
}
