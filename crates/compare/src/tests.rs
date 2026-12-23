use super::*;
use crate::transfer::{copy, keep, undo, undoable, Copy};
use std::fs;

/// A new folder with a space and Cyrillic in its name, removed at the end.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        static HISTORY: std::sync::Once = std::sync::Once::new();
        let base = std::env::temp_dir().join(format!("compare-{}", std::process::id()));
        HISTORY.call_once(|| std::env::set_var("LITEBRISK_IDE_CONFIG_DIR", base.join("config")));
        let d = base.join(format!("{name} тест"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Self(d)
    }

    fn write(&self, rel: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p
    }

    fn age(&self, rel: &str, secs: u64) {
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(secs);
        fs::File::options().write(true).open(self.0.join(rel)).unwrap().set_modified(t).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compare(a: &Dir, b: &Dir, o: Options) -> Vec<(String, Status)> {
    let ignore = Ignore::excluded_in(&[&a.0, &b.0], &a.0);
    let p = Progress::default();
    let mut rows = pair(scan(&a.0, &ignore, &p).unwrap().entries, scan(&b.0, &ignore, &p).unwrap().entries, o);
    assert!(decide_local(&mut rows, &a.0, &b.0, o, &p));
    rows.into_iter().map(|r| (r.path, r.status)).collect()
}

fn same(a: &[u8], b: &[u8], ignore: bool) -> Same {
    same_content(a, b, ignore, &|| false).unwrap()
}

#[test]
fn what_differs_and_what_is_missing() {
    let (a, b) = (Dir::new("pair-a"), Dir::new("pair-b"));
    a.write("одно/файл 1.py", "x = 1\n");
    b.write("одно/файл 1.py", "x = 1\n");
    a.age("одно/файл 1.py", 1000);
    a.write("changed.py", "aaa");
    b.write("changed.py", "bbb");
    b.age("changed.py", 1000);
    a.write("size.py", "a");
    b.write("size.py", "ab");
    a.write("left.py", "");
    b.write("z/right.py", "");
    fs::create_dir_all(a.0.join("empty")).unwrap();
    for ignored in [".git/HEAD", ".venv/pyvenv.cfg", "node_modules/x.js", "__pycache__/a.pyc"] {
        a.write(ignored, "1");
    }
    assert_eq!(
        compare(&a, &b, Options::default()),
        [
            ("changed.py".to_string(), Status::Different),
            ("empty".into(), Status::LeftOnly),
            ("left.py".into(), Status::LeftOnly),
            ("size.py".into(), Status::Different),
            ("z/right.py".into(), Status::RightOnly),
            ("одно/файл 1.py".into(), Status::Equal),
        ]
    );
}

#[test]
fn the_users_marks_and_patterns_leave_out() {
    let a = Dir::new("marks");
    a.write("data/big.csv", "1");
    a.write("src/app.log", "1");
    a.write("src/app.py", "1");
    let mut marks = Structure::default();
    marks.set("data", Some(project::Mark::Excluded));
    marks.save(&a.0).unwrap();
    let list = |i: &Ignore| scan(&a.0, i, &Progress::default()).unwrap().entries.into_keys().collect::<Vec<_>>();
    assert!(!list(&Ignore::excluded_in(&[&a.0], &a.0)).contains(&"data/big.csv".to_string()));
    let p = Ignore::default().with_patterns(&["*.log".into(), " data/ ".into(), "".into()], "");
    assert!(list(&p).contains(&"src/app.py".to_string()));
    assert!(!list(&p).iter().any(|p| p.ends_with(".log") || p.starts_with("data")));
    assert!(p.skips_path("data/x/y.csv", false) && !p.skips_path("src/app.py", false));
}

#[test]
fn line_ends() {
    assert_eq!(same(b"a\r\nb\r\n", b"a\nb\n", false), Same::No);
    assert_eq!(same(b"a\r\nb\r\n", b"a\nb\n", true), Same::Text);
    assert_eq!(same(b"a\r\nb", b"a\r\nb", true), Same::Exactly);
    assert_eq!(same(b"a\rb", b"a\nb", true), Same::No, "a lone CR is no line end");
    assert_eq!(same(b"a\r", b"a", true), Same::No);
    assert_eq!(same(b"\0a\r\n", b"\0a\n", true), Same::No, "a binary file");
    assert_eq!(same(b"", b"", true), Same::Exactly);
    assert_eq!(same(b"", b"a", true), Same::No);
    // The CR and the LF in different pieces, and the sides out of step from the first line on.
    let lf = "x".repeat(99) + "\n";
    let crlf = lf.replace('\n', "\r\n");
    assert_eq!(same(crlf.repeat(5000).as_bytes(), lf.repeat(5000).as_bytes(), true), Same::Text);
    assert_eq!(same((crlf.repeat(5000) + "y").as_bytes(), lf.repeat(5000).as_bytes(), true), Same::No);
    let mut split = "x".repeat(CHUNK - 1) + "\r\n";
    assert_eq!(same(split.as_bytes(), split.replace('\r', "").as_bytes(), true), Same::Text);
    split.push('z');
    assert_eq!(same(split.as_bytes(), split.replace('\r', "").as_bytes(), true), Same::Text);
}

#[test]
fn names_that_differ_in_case() {
    let e = Entry { kind: Kind::File, size: 1, mtime: 5 };
    let l: Listing = [("README.md".to_string(), e.clone())].into();
    let r: Listing = [("Readme.md".to_string(), e)].into();
    assert_eq!(pair(l.clone(), r.clone(), Options::default()).len(), 2);
    let rows = pair(l, r, Options { ignore_case: true, ..Options::default() });
    assert_eq!((rows.len(), rows[0].on_right(), &rows[0].status), (1, "Readme.md", &Status::Equal));
}

#[test]
fn a_file_against_a_folder_and_cancelling() {
    let (a, b) = (Dir::new("kind-a"), Dir::new("kind-b"));
    a.write("x", "file");
    fs::create_dir_all(b.0.join("x")).unwrap();
    assert_eq!(compare(&a, &b, Options::default()), [("x".to_string(), Status::Different)]);
    let p = Progress::default();
    p.cancel();
    assert!(scan(&a.0, &Ignore::default(), &p).is_err());
    assert!(scan(&a.0.join("missing"), &Ignore::default(), &Progress::default()).is_err());
}

#[cfg(unix)]
#[test]
fn links_are_not_followed_in_circles() {
    use std::os::unix::fs::symlink;
    let a = Dir::new("links");
    a.write("real.py", "1");
    symlink("..", a.0.join("up")).unwrap();
    symlink("real.py", a.0.join("link.py")).unwrap();
    symlink("nowhere", a.0.join("broken")).unwrap();
    let s = scan(&a.0, &Ignore::default(), &Progress::default()).unwrap().entries;
    assert_eq!(s["up"].kind, Kind::Link("..".into()));
    assert_eq!(s["broken"].kind, Kind::Link("nowhere".into()));
    assert_eq!((&s["link.py"].kind, s["link.py"].size), (&Kind::File, 1));
}

#[test]
fn copy_and_undo() {
    let (a, b) = (Dir::new("copy-a"), Dir::new("copy-b"));
    a.write("new/deep/n.py", "new\n");
    a.write("text.py", "after\n");
    a.write("data.bin", [0u8, 159, 1]);
    let before = "до\r\nпосле\r\n";
    b.write("text.py", before);
    b.age("text.py", 5000);
    b.write("data.bin", [0u8, 159, 2]);
    let files: Vec<Copy> =
        ["new/deep/n.py", "text.py", "data.bin", "gone.py"].iter().map(|f| Copy { from: a.0.join(f), to: b.0.join(f) }).collect();
    assert_eq!(files.iter().map(|f| undoable(&f.to)).collect::<Vec<_>>(), [true, true, false, true]);
    let out = copy(&files, &Progress::default());
    assert_eq!((out.done.len(), out.failed.len()), (3, 1));
    assert_eq!(fs::read_to_string(b.0.join("text.py")).unwrap(), "after\n");
    assert!(compare(&a, &b, Options::default()).iter().all(|r| r.1 == Status::Equal), "times are kept");
    assert_eq!(fs::read_dir(&b.0).unwrap().count(), 3, "no temp file is left");
    let (n, failed) = undo(out.done);
    assert_eq!((n, failed.len()), (2, 1));
    assert!(failed[0].0.ends_with("data.bin"));
    assert_eq!(fs::read_to_string(b.0.join("text.py")).unwrap(), before);
    assert!(!b.0.join("new").exists());
}

#[test]
fn undo_leaves_later_changes_alone() {
    let (a, b) = (Dir::new("late-a"), Dir::new("late-b"));
    a.write("t.py", "1\n");
    b.write("t.py", "2\n");
    let out = copy(&[Copy { from: a.0.join("t.py"), to: b.0.join("t.py") }], &Progress::default());
    b.write("t.py", "typed since\n");
    let (n, failed) = undo(out.done);
    assert_eq!((n, failed.len()), (0, 1));
    assert_eq!(fs::read_to_string(b.0.join("t.py")).unwrap(), "typed since\n");
    assert!(keep(&b.0.join("missing")).is_none());
}

#[test]
fn a_huge_listing_pairs_quickly() {
    let e = Entry { kind: Kind::File, size: 1, mtime: 5 };
    let l: Listing = (0..200_000).map(|i| (format!("d{}/f{i}.py", i % 100), e.clone())).collect();
    let started = std::time::Instant::now();
    assert_eq!(pair(l.clone(), l, Options::default()).len(), 200_000);
    assert!(started.elapsed().as_secs() < 10);
}
