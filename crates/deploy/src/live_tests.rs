//! Deployment and the server's files against a real OpenSSH server: the host as `ssh` takes it
//! in `LITEBRISK_IDE_TEST_SSH`, an existing folder there for the tests in
//! `LITEBRISK_IDE_TEST_SSH_FOLDER`. Skipped when unset. Each test works in a new folder in it
//! and deletes that at its end.

use crate::sftp::Kind;
use crate::{browse, copies, local_files, Config, Direction, Memory, Server, Status};
use compare::{Ignore, Progress};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Live {
    cfg: Config,
    root: PathBuf,
}

impl Live {
    fn new(name: &str) -> Option<Live> {
        let (Ok(host), Ok(folder)) = (std::env::var("LITEBRISK_IDE_TEST_SSH"), std::env::var("LITEBRISK_IDE_TEST_SSH_FOLDER")) else {
            eprintln!("LITEBRISK_IDE_TEST_SSH and LITEBRISK_IDE_TEST_SSH_FOLDER not set");
            return None;
        };
        let name = format!("{name} {}", std::process::id());
        let root = std::env::temp_dir().join(format!("litebrisk deploy {name}"));
        std::fs::create_dir_all(&root).unwrap();
        Some(Live { cfg: Config { host, folder: format!("{}/{name}", folder.trim_end_matches('/')), ..Config::default() }, root })
    }

    fn connect(&self) -> Server {
        Server::connect(&self.cfg, &Arc::default()).unwrap()
    }

    fn write(&self, rel: &str, data: impl AsRef<[u8]>) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }

    /// Runs a script in the folder on the server, past the code under test.
    fn there(&self, script: &str) -> String {
        run::ssh::run_script(&self.cfg.host, &format!("set -e\ncd {}\n{script}", run::ssh::quote(&self.cfg.folder)), None).unwrap().trim_end().to_string()
    }

    fn finish(self, mut s: Server) {
        let folder = s.folder().to_string();
        assert!(folder.ends_with(&std::process::id().to_string()), "{folder}");
        let out = s.delete_all(&[folder], &Progress::default());
        assert!(out.done == 1 && out.failed.is_empty(), "{out:?}");
        std::fs::remove_dir_all(&self.root).unwrap();
    }
}

fn upload(s: &mut Server, l: &Live, memory: &mut Memory) -> (Vec<(String, Status)>, crate::Outcome) {
    let p = Progress::default();
    let (files, unreadable) = local_files(&l.root, "", &l.cfg, &p).unwrap();
    assert!(unreadable.is_empty());
    let plan = s.plan(Direction::Upload, &l.root, &files, memory, &p).unwrap();
    assert!(plan.blocked.is_empty(), "{:?}", plan.blocked);
    let items: Vec<_> = plan.items.into_iter().filter(|i| i.status != Status::Same).collect();
    let out = s.upload(&l.root, &items, memory, &p);
    (items.into_iter().map(|i| (i.rel, i.status)).collect(), out)
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

#[test]
#[ignore]
fn project_goes_there_and_back() {
    let Some(l) = Live::new("project") else { return };
    let mut s = l.connect();
    assert!(s.is_missing());
    let mut memory = Memory::load(&l.root, &l.cfg);
    let names = ["app.py", "with space/a b.txt", "тека/файл ї.txt", "quotes ' $HOME `x`.txt", "empty.txt"];
    for n in names {
        l.write(n, if n == "empty.txt" { "" } else { n });
    }
    l.write(".env", "SECRET=1");
    // The first upload makes the folder; the secret stays here.
    let (sent, out) = upload(&mut s, &l, &mut memory);
    assert_eq!((sent.len(), out.done, out.failed.len()), (5, 5, 0), "{sent:?} {out:?}");
    assert!(sent.iter().all(|i| i.1 == Status::New));
    assert_eq!(l.there("find . -type f | wc -l; cat 'тека/файл ї.txt'"), "5\nтека/файл ї.txt");
    // The time of the file here is its time there.
    let seconds = std::fs::metadata(l.root.join("app.py")).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    assert_eq!(l.there("stat -c %Y app.py"), seconds.to_string());
    assert!(upload(&mut s, &l, &mut memory).0.is_empty(), "nothing is sent twice");

    // Another connection, as after a restart of the IDE; the mode there is kept.
    memory.save(&l.root).unwrap();
    let mut memory = Memory::load(&l.root, &l.cfg);
    assert_eq!(memory.files.len(), 5);
    drop(s);
    let mut s = l.connect();
    assert!(!s.is_missing());
    l.there("chmod 750 app.py");
    l.write("app.py", "print('new')\n");
    assert_eq!(upload(&mut s, &l, &mut memory).0, [("app.py".to_string(), Status::Update)]);
    assert_eq!(l.there("stat -c %a app.py; cat app.py"), "750\nprint('new')");

    // Someone changed it there: told before, and refused when it happens after the plan.
    l.there("echo theirs > app.py");
    l.write("app.py", "print('mine')\n");
    let p = Progress::default();
    let plan = s.plan(Direction::Upload, &l.root, &["app.py".into()], &mut memory, &p).unwrap();
    assert_eq!(plan.items[0].status, Status::Changed);
    l.there("echo 'theirs again' > app.py");
    let out = s.upload(&l.root, &plan.items, &mut memory, &p);
    assert_eq!((out.done, out.failed.len()), (0, 1));
    assert_eq!(l.there("cat app.py; ls -A | wc -l"), "theirs again\n5", "no temporary file is left");
    let plan = s.plan(Direction::Download, &l.root, &["app.py".into()], &mut memory, &p).unwrap();
    assert_eq!(s.download(&l.root, &plan.items, &mut memory, &p).done, 1);
    assert_eq!(read(&l.root.join("app.py")), "theirs again\n");

    // A link is written through, and shown as one.
    l.there("ln -s app.py link.py; ln -s nowhere dead; ln -s . loop");
    let list = s.list("", &Ignore::default(), &p).unwrap();
    assert!(list.entries.len() >= 6, "{:?}", list.entries.keys());
    l.write("link.py", "through the link\n");
    let plan = s.plan(Direction::Upload, &l.root, &["link.py".into()], &mut memory, &p).unwrap();
    assert_eq!(s.upload(&l.root, &plan.items, &mut memory, &p).done, 1);
    assert_eq!(l.there("readlink link.py; cat app.py"), "app.py\nthrough the link");

    // A folder that cannot be written, and one that cannot be read.
    l.there("mkdir locked shut; echo x > locked/a.txt; chmod 555 locked; chmod 000 shut");
    l.write("locked/a.txt", "y");
    l.write("locked/new.txt", "y");
    l.write("shut/a.txt", "y");
    let names = ["locked/a.txt", "locked/new.txt", "shut/a.txt"].map(String::from);
    let plan = s.plan(Direction::Upload, &l.root, &names, &mut memory, &p).unwrap();
    let failed = [plan.blocked, s.upload(&l.root, &plan.items, &mut memory, &p).failed].concat();
    eprintln!("{failed:#?}");
    assert_eq!(failed.len(), 3);
    assert!(failed.iter().all(|f| f.1.to_lowercase().contains("permission")), "{failed:?}");
    assert_eq!(s.count(&[s.folder().to_string()], &p).unwrap(), [None]);
    l.there("chmod 755 locked shut");
    l.finish(s);
}

#[test]
#[ignore]
fn files_of_the_server() {
    let Some(l) = Live::new("browse") else { return };
    let p = Progress::default();
    let mut s = l.connect();
    let dir = s.folder().to_string();
    let at = |n: &str| browse::child(&dir, n);
    s.create(&dir, true).unwrap();
    s.create(&at("Нова тека"), true).unwrap();
    s.create(&at("a file"), false).unwrap();
    assert!(s.create(&at("a file"), false).is_err());
    s.set_mode(&at("a file"), 0o640).unwrap();
    l.there("ln -s 'Нова тека' to; ln -s /nowhere dead; mkfifo pipe; echo find > 'Нова тека/Знайди.TXT'; printf x > \"$(printf 'bad\\377')\"");
    let list = s.entries(&dir).unwrap();
    let seen: Vec<_> = list.iter().map(|e| (e.name.as_str(), e.kind, e.is_dir)).collect();
    assert_eq!(seen, [("to", Kind::Link, true), ("Нова тека", Kind::Dir, true), ("a file", Kind::File, false), ("dead", Kind::Link, false), ("pipe", Kind::Other, false)]);
    assert_eq!((list[2].mode.map(|m| m & 0o777), list[0].to.as_deref()), (Some(0o640), Some("Нова тека")));
    let found = s.find(&dir, "знайди", 10, &p).unwrap();
    assert_eq!(found.files.iter().map(|f| f.0.clone()).collect::<Vec<_>>(), [at("Нова тека/Знайди.TXT")]);
    assert!(s.rename(&at("a file"), &at("dead")).is_err(), "never over something");
    s.rename(&at("a file"), &at("b ' file")).unwrap();

    // Opened in the editor, saved, and saved again after someone changed it there.
    let path = at("Нова тека/Знайди.TXT");
    let mut copy = copies::open(&mut s, &l.root, &l.cfg.host, &path, 1 << 20, &p).unwrap();
    assert_eq!(read(&copy.file), "find\n");
    std::fs::write(&copy.file, "edited").unwrap();
    assert_eq!(copy.send(&mut s, false, &p), Ok(copies::Sent::Done));
    assert_eq!(l.there("cat 'Нова тека/Знайди.TXT'"), "edited");
    l.there("echo theirs > 'Нова тека/Знайди.TXT'");
    std::fs::write(&copy.file, "edited again").unwrap();
    assert_eq!(copy.send(&mut s, false, &p), Ok(copies::Sent::Changed));
    assert_eq!(copy.send(&mut s, true, &p), Ok(copies::Sent::Done));
    assert_eq!(l.there("cat 'Нова тека/Знайди.TXT'"), "edited again");

    // Folders both ways.
    l.write("send/x/ї.bin", [0, 159, 146, 150]);
    l.write("send/y", "y");
    let (moves, blocked) = s.plan_send(&[l.root.join("send")], &at("Нова тека"), &p).unwrap();
    assert_eq!((moves.len(), blocked.len(), s.copy(Direction::Upload, &moves, &p).done), (2, 0, 2));
    let (moves, blocked) = s.plan_fetch(&[at("Нова тека")], &l.root.join("got"), &p).unwrap();
    assert_eq!((moves.len(), blocked.len(), s.copy(Direction::Download, &moves, &p).done), (3, 0, 3));
    assert_eq!(std::fs::read(l.root.join("got/Нова тека/send/x/ї.bin")).unwrap(), [0, 159, 146, 150]);

    // What has a name that cannot be asked for again is not deleted, nor anything around it.
    let out = s.delete_all(std::slice::from_ref(&dir), &p);
    assert_eq!(out.done, 0);
    assert_eq!(l.there("ls -A | wc -l"), "6");
    // A link goes, what it leads to stays.
    assert_eq!(s.delete_all(&[at("to")], &p).done, 1);
    l.there("rm \"$(printf 'bad\\377')\"; test -f 'Нова тека/Знайди.TXT'");
    assert!(s.entries("/root").unwrap_err().to_lowercase().contains("permission"));
    l.finish(s);
}

#[test]
#[ignore]
fn large_files_cancel_and_a_lost_connection() {
    let Some(l) = Live::new("large") else { return };
    const SIZE: usize = 32 << 20;
    // Does not compress, and no two parts are alike.
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let data: Vec<u8> = (0..SIZE / 8)
        .flat_map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()
        })
        .collect();
    l.write("big.bin", &data);
    let mut memory = Memory::load(&l.root, &l.cfg);
    let mut s = l.connect();
    let started = Instant::now();
    assert_eq!(upload(&mut s, &l, &mut memory).1.done, 1);
    eprintln!("up: {} MB in {:.1?}", SIZE >> 20, started.elapsed());
    std::fs::remove_file(l.root.join("big.bin")).unwrap();
    let p = Progress::default();
    let plan = s.plan(Direction::Download, &l.root, &["big.bin".into()], &mut memory, &p).unwrap();
    let started = Instant::now();
    assert_eq!(s.download(&l.root, &plan.items, &mut memory, &p).done, 1);
    eprintln!("down: {} MB in {:.1?}", SIZE >> 20, started.elapsed());
    assert!(std::fs::read(l.root.join("big.bin")).unwrap() == data);

    // Cancelled in the middle, up and down: the old files stay whole, nothing is left beside them.
    let sum = l.there("sha256sum < big.bin");
    let mut other = data.clone();
    other[SIZE - 1] ^= 1;
    l.write("big.bin", &other);
    for d in [Direction::Upload, Direction::Download] {
        let progress = Arc::new(Progress::default());
        let mut s = Server::connect(&l.cfg, &progress).unwrap();
        let plan = s.plan(d, &l.root, &["big.bin".into()], &mut memory, &progress).unwrap();
        let stop = progress.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            stop.cancel();
            Instant::now()
        });
        let out = match d {
            Direction::Upload => s.upload(&l.root, &plan.items, &mut memory, &progress),
            Direction::Download => s.download(&l.root, &plan.items, &mut memory, &progress),
        };
        let took = t.join().unwrap().elapsed();
        assert_eq!((out.done, out.failed.len()), (0, 0), "{d:?}: {:?}", out.failed);
        eprintln!("{d:?} stopped {took:.1?} after Cancel");
        assert_eq!(l.there("sha256sum < big.bin; ls -A"), format!("{sum}\nbig.bin"));
        assert!(std::fs::read(l.root.join("big.bin")).unwrap() == other);
    }

    // The connection is lost in the middle: said so, at once, and the file there is whole.
    let plan = s.plan(Direction::Upload, &l.root, &["big.bin".into()], &mut memory, &p).unwrap();
    let cut = s.cut_after(Duration::from_millis(250));
    let out = s.upload(&l.root, &plan.items, &mut memory, &p);
    let took = cut.join().unwrap().elapsed();
    eprintln!("told {took:.1?} after the connection was lost: {:?}", out.failed);
    assert_eq!((out.done, out.failed.len()), (0, 1));
    assert!(took < Duration::from_secs(3) && !s.is_connected());
    assert_eq!(l.there("sha256sum < big.bin"), sum);
    // The next connection goes on.
    let mut s = l.connect();
    assert_eq!(upload(&mut s, &l, &mut memory).1.done, 1);
    assert_ne!(l.there("sha256sum < big.bin"), sum);
    assert_eq!(l.there("ls -A"), "big.bin", "what the lost connection left is gone");
    l.finish(s);
}
