use crate::sftp::{Kind, Sftp};
use crate::{local_files, Config, Direction, Item, Memory, Server, Status};
use compare::{Ignore, Progress};
use std::collections::BTreeMap;
use std::io::{PipeReader, PipeWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What the fake server is made to do.
#[derive(Clone, Copy, Default)]
struct Ways {
    /// Only the RENAME of the standard, which does not replace.
    old_rename: bool,
    /// Reads give at most this many bytes.
    short_reads: Option<usize>,
    /// The connection breaks at this write.
    break_at_write: Option<usize>,
    /// Every write fails, as on a full disk.
    full: bool,
}

#[derive(Clone)]
struct Node {
    mode: u32,
    mtime: u32,
    data: Vec<u8>,
}

/// Files in memory by path. A link's target is its data.
type Files = Arc<Mutex<BTreeMap<String, Node>>>;

const DIR: u32 = 0o040755;
const FILE: u32 = 0o100644;
const LINK: u32 = 0o120777;

fn node(mode: u32, data: &[u8]) -> Node {
    Node { mode, mtime: 1_700_000_000, data: data.to_vec() }
}

fn host(files: &[(&str, u32, &str)]) -> Files {
    let mut m: BTreeMap<String, Node> = ["/", "/home", "/home/me"].map(|d| (d.to_string(), node(DIR, b""))).into();
    m.extend(files.iter().map(|(p, mode, d)| (p.to_string(), node(*mode, d.as_bytes()))));
    Arc::new(Mutex::new(m))
}

fn text(files: &Files, path: &str) -> Option<String> {
    files.lock().unwrap().get(path).map(|n| String::from_utf8_lossy(&n.data).into_owned())
}

/// SFTP version 3 as OpenSSH's server speaks it, over `files`.
fn serve(files: Files, ways: Ways, mut r: PipeReader, mut w: PipeWriter) {
    let mut handles: BTreeMap<u32, (String, bool)> = BTreeMap::new();
    let (mut next, mut writes) = (0u32, 0);
    loop {
        let mut len = [0; 4];
        if r.read_exact(&mut len).is_err() {
            return;
        }
        let mut b = vec![0; u32::from_be_bytes(len) as usize];
        r.read_exact(&mut b).unwrap();
        let kind = b[0];
        if kind == 1 {
            let mut v = vec![2, 0, 0, 0, 3];
            if !ways.old_rename {
                put(&mut v, b"posix-rename@openssh.com");
                put(&mut v, b"1");
            }
            send(&mut w, &v);
            continue;
        }
        let id = b[1..5].to_vec();
        let mut at = 5;
        let mut u32_at = |b: &[u8]| {
            at += 4;
            u32::from_be_bytes(b[at - 4..at].try_into().unwrap())
        };
        let mut reply = Vec::new();
        let status = |code: u32| {
            let mut v = vec![101];
            v.extend(&id);
            v.extend(code.to_be_bytes());
            put(&mut v, b"Failure");
            put(&mut v, b"en");
            v
        };
        let mut m = files.lock().unwrap();
        let mut rest = &b[5..];
        let mut string = || {
            let n = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            let s = rest[4..4 + n].to_vec();
            rest = &rest[4 + n..];
            s
        };
        let first = string();
        let path = String::from_utf8_lossy(&first).into_owned();
        let resolved = |m: &BTreeMap<String, Node>, p: &str| match m.get(p) {
            Some(n) if n.mode & 0o170000 == 0o120000 => String::from_utf8_lossy(&n.data).into_owned(),
            _ => p.to_string(),
        };
        let handle = first.get(..4).map(|h| u32::from_be_bytes(h.try_into().unwrap()));
        match kind {
            16 => {
                let p = if path == "." { "/home/me".to_string() } else { resolved(&m, &path) };
                reply.extend([104]);
                reply.extend(&id);
                reply.extend(1u32.to_be_bytes());
                put(&mut reply, p.as_bytes());
                put(&mut reply, b"");
                reply.extend(0u32.to_be_bytes());
            }
            19 => {
                reply.extend([104]);
                reply.extend(&id);
                reply.extend(1u32.to_be_bytes());
                put(&mut reply, &m[&path].data);
                put(&mut reply, b"");
                reply.extend(0u32.to_be_bytes());
            }
            7 | 17 => {
                let p = if kind == 17 { resolved(&m, &path) } else { path };
                match m.get(&p) {
                    Some(n) => {
                        reply.extend([105]);
                        reply.extend(&id);
                        attrs(&mut reply, n);
                    }
                    None => reply = status(2),
                }
            }
            3 => {
                let flags = u32_at(&b[first.len() + 4..]);
                let taken = m.contains_key(&path);
                if flags & 0x20 != 0 && taken || flags & 1 != 0 && !taken {
                    reply = status(if taken { 4 } else { 2 });
                } else {
                    if flags & 2 != 0 {
                        m.insert(path.clone(), node(FILE, b""));
                    }
                    next += 1;
                    handles.insert(next, (path, false));
                    reply.extend([102]);
                    reply.extend(&id);
                    put(&mut reply, &next.to_be_bytes());
                }
            }
            11 => match m.get(&path) {
                // A folder without any rights cannot be read.
                Some(n) if n.mode == 0o040000 => reply = status(3),
                Some(n) if n.mode & 0o170000 == 0o040000 => {
                    next += 1;
                    handles.insert(next, (path, false));
                    reply.extend([102]);
                    reply.extend(&id);
                    put(&mut reply, &next.to_be_bytes());
                }
                _ => reply = status(2),
            },
            12 => {
                let h = handles.get_mut(&handle.unwrap()).unwrap();
                if std::mem::replace(&mut h.1, true) {
                    reply = status(1);
                } else {
                    let dir = if h.0 == "/" { String::new() } else { h.0.clone() };
                    let list: Vec<_> = m.iter().filter(|(p, _)| p.strip_prefix(&dir).and_then(|p| p.strip_prefix('/')).is_some_and(|n| !n.is_empty() && !n.contains('/'))).collect();
                    reply.extend([104]);
                    reply.extend(&id);
                    reply.extend((list.len() as u32 + 1).to_be_bytes());
                    put(&mut reply, b"..");
                    put(&mut reply, b"");
                    attrs(&mut reply, &node(DIR, b""));
                    for (p, n) in list {
                        // "%2F" stands for a slash that a hostile server puts into a name.
                        put(&mut reply, p.rsplit('/').next().unwrap().replace("%2F", "/").as_bytes());
                        put(&mut reply, b"");
                        attrs(&mut reply, n);
                    }
                }
            }
            4 => {
                handles.remove(&handle.unwrap());
                reply = status(0);
            }
            5 => {
                let data = &m[&handles[&handle.unwrap()].0].data;
                let from = u64::from_be_bytes(b[13..21].try_into().unwrap()) as usize;
                let n = u32::from_be_bytes(b[21..25].try_into().unwrap()) as usize;
                let n = ways.short_reads.map_or(n, |s| s.min(n));
                if from >= data.len() {
                    reply = status(1);
                } else {
                    reply.extend([103]);
                    reply.extend(&id);
                    put(&mut reply, &data[from..data.len().min(from + n)]);
                }
            }
            6 => {
                writes += 1;
                if ways.break_at_write == Some(writes) {
                    return;
                }
                if ways.full {
                    reply = status(4);
                } else {
                    let at = u64::from_be_bytes(b[13..21].try_into().unwrap()) as usize;
                    let data = &mut m.get_mut(&handles[&handle.unwrap()].0).unwrap().data;
                    data.resize(at.max(data.len()), 0);
                    data.truncate(at);
                    data.extend(&b[25..]);
                    reply = status(0);
                }
            }
            10 => {
                let n = m.get_mut(&handles[&handle.unwrap()].0).unwrap();
                let flags = u32::from_be_bytes(b[13..17].try_into().unwrap());
                if flags & 4 != 0 {
                    n.mode = 0o100000 | u32::from_be_bytes(b[17..21].try_into().unwrap());
                }
                n.mtime = u32::from_be_bytes(b[b.len() - 4..].try_into().unwrap());
                reply = status(0);
            }
            9 => match m.get_mut(&path) {
                Some(n) => {
                    n.mode = n.mode & 0o170000 | u32::from_be_bytes(b[b.len() - 4..].try_into().unwrap());
                    reply = status(0);
                }
                None => reply = status(2),
            },
            13 => match m.get(&path).map(|n| n.mode & 0o170000 == 0o040000) {
                Some(false) => {
                    m.remove(&path);
                    reply = status(0);
                }
                dir => reply = status(if dir.is_some() { 4 } else { 2 }),
            },
            15 => {
                let full = m.keys().any(|p| p.strip_prefix(&path).is_some_and(|p| p.starts_with('/')));
                reply = status(if full || m.remove(&path).is_none() { 4 } else { 0 });
            }
            14 => {
                m.insert(path, node(DIR, b""));
                reply = status(0);
            }
            18 | 200 => {
                let (from, to) = if kind == 200 { (string(), string()) } else { (first, string()) };
                let (from, to) = (String::from_utf8(from).unwrap(), String::from_utf8(to).unwrap());
                if kind == 18 && m.contains_key(&to) {
                    reply = status(4);
                } else {
                    let n = m.remove(&from).unwrap();
                    m.insert(to, n);
                    reply = status(0);
                }
            }
            other => panic!("request {other}"),
        }
        drop(m);
        send(&mut w, &reply);
    }
}

fn put(v: &mut Vec<u8>, s: &[u8]) {
    v.extend((s.len() as u32).to_be_bytes());
    v.extend(s);
}

fn attrs(v: &mut Vec<u8>, n: &Node) {
    v.extend((1u32 | 4 | 8).to_be_bytes());
    v.extend((n.data.len() as u64).to_be_bytes());
    v.extend(n.mode.to_be_bytes());
    v.extend(n.mtime.to_be_bytes());
    v.extend(n.mtime.to_be_bytes());
}

fn send(w: &mut PipeWriter, body: &[u8]) {
    let mut v = (body.len() as u32).to_be_bytes().to_vec();
    v.extend(body);
    // The client may have gone away.
    let _ = w.write_all(&v);
}

fn connect_with(files: &Files, folder: &str, ways: Ways) -> Server {
    let (server_reads, to_server) = std::io::pipe().unwrap();
    let (from_server, server_writes) = std::io::pipe().unwrap();
    let files = files.clone();
    std::thread::spawn(move || serve(files, ways, server_reads, server_writes));
    Server::over(from_server, to_server, folder).unwrap()
}

fn connect(files: &Files) -> Server {
    connect_with(files, "/srv/мой app", Ways::default())
}

struct Project {
    root: PathBuf,
    memory: Memory,
}

impl Project {
    fn new(name: &str) -> Self {
        static CONFIG: std::sync::Once = std::sync::Once::new();
        let base = std::env::temp_dir().join(format!("deploy-{}", std::process::id()));
        CONFIG.call_once(|| std::env::set_var("LITEBRISK_IDE_CONFIG_DIR", base.join("config")));
        let root = base.join(format!("{name} проект"));
        std::fs::create_dir_all(&root).unwrap();
        Self { root, memory: Memory::default() }
    }

    fn write(&self, rel: &str, text: impl AsRef<[u8]>) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap()
    }

    fn plan(&mut self, s: &mut Server, d: Direction, files: &[&str]) -> Vec<Item> {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        let plan = s.plan(d, &self.root, &files, &mut self.memory, &Progress::default()).unwrap();
        assert_eq!(plan.blocked, []);
        plan.items
    }

    fn upload(&mut self, s: &mut Server, files: &[&str]) -> crate::Outcome {
        let items = self.plan(s, Direction::Upload, files);
        s.upload(&self.root, &items, &mut self.memory, &Progress::default())
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn statuses(items: &[Item]) -> Vec<Status> {
    items.iter().map(|i| i.status).collect()
}

fn temporary(files: &Files) -> Vec<String> {
    files.lock().unwrap().keys().filter(|p| p.contains(".litebrisk-")).cloned().collect()
}

#[test]
fn first_upload_makes_the_folder_and_odd_names_are_only_names() {
    let files = host(&[]);
    let mut p = Project::new("first");
    let names = ["a b's $(x).py", "-rf", "пакет/модуль ; rm.py", "empty.py"];
    for n in &names[..3] {
        p.write(n, format!("# {n}"));
    }
    p.write("empty.py", "");
    let mut s = connect(&files);
    assert!(s.is_missing());
    let items = p.plan(&mut s, Direction::Upload, &names);
    assert!(items.iter().all(|i| i.status == Status::New));
    let out = s.upload(&p.root, &items, &mut p.memory, &Progress::default());
    assert_eq!((out.done, out.failed), (4, vec![]));
    for n in &names[..3] {
        assert_eq!(text(&files, &format!("/srv/мой app/{n}")), Some(format!("# {n}")));
    }
    assert_eq!(temporary(&files), Vec::<String>::new());
    // Now both sides are known to be the same, by their times too.
    assert!(statuses(&p.plan(&mut s, Direction::Upload, &names)).iter().all(|s| *s == Status::Same));
    p.memory = Memory::default();
    assert!(statuses(&p.plan(&mut connect(&files), Direction::Download, &names)).iter().all(|s| *s == Status::Same));
}

#[test]
fn says_what_is_overwritten() {
    let files = host(&[("/srv/мой app", DIR, ""), ("/srv/мой app/same.py", FILE, "same"), ("/srv/мой app/other.py", 0o100755, "theirs")]);
    let mut p = Project::new("overwrite");
    p.write("same.py", "same");
    p.write("other.py", "mine!!");
    let mut s = connect(&files);
    assert_eq!(statuses(&p.plan(&mut s, Direction::Upload, &["same.py", "other.py"])), [Status::Same, Status::Unknown]);
    assert_eq!(p.upload(&mut s, &["other.py"]).done, 1);
    assert_eq!(files.lock().unwrap()["/srv/мой app/other.py"].mode, 0o100755, "the permissions stay");
    // Changed here only.
    p.write("other.py", "mine, longer");
    assert_eq!(statuses(&p.plan(&mut s, Direction::Upload, &["other.py"])), [Status::Update]);
    // Changed there too.
    files.lock().unwrap().insert("/srv/мой app/other.py".into(), node(FILE, b"theirs again"));
    let items = p.plan(&mut s, Direction::Upload, &["other.py"]);
    assert_eq!(statuses(&items), [Status::Changed]);
    // And once more between the question and the answer: refused, nothing is lost.
    files.lock().unwrap().insert("/srv/мой app/other.py".into(), node(FILE, b"at the last moment"));
    let out = s.upload(&p.root, &items, &mut p.memory, &Progress::default());
    assert_eq!((out.done, out.failed.len()), (0, 1));
    assert_eq!(text(&files, "/srv/мой app/other.py").unwrap(), "at the last moment");
    assert_eq!(temporary(&files), Vec::<String>::new());
}

#[test]
fn a_server_without_the_replacing_rename() {
    let files = host(&[("/srv", DIR, ""), ("/srv/a.py", FILE, "old")]);
    let mut p = Project::new("rename");
    p.write("a.py", "newer");
    let mut s = connect_with(&files, "/srv/", Ways { old_rename: true, ..Ways::default() });
    assert_eq!(p.upload(&mut s, &["a.py"]).failed, []);
    assert_eq!(text(&files, "/srv/a.py").unwrap(), "newer");
    assert_eq!(temporary(&files), Vec::<String>::new());
}

#[test]
fn a_link_is_written_through() {
    let files = host(&[("/srv", DIR, ""), ("/srv/a.py", LINK, "/shared/a.py"), ("/shared", DIR, ""), ("/shared/a.py", FILE, "old")]);
    let mut p = Project::new("link");
    p.write("a.py", "newer");
    let mut s = connect_with(&files, "/srv", Ways::default());
    assert_eq!(p.upload(&mut s, &["a.py"]).failed, []);
    assert_eq!(text(&files, "/shared/a.py").unwrap(), "newer");
    assert_eq!(files.lock().unwrap()["/srv/a.py"].mode, LINK);
}

#[test]
fn an_interrupted_upload_leaves_the_old_file_whole() {
    let big = "x".repeat(3_000_000);
    for ways in [Ways { break_at_write: Some(40), ..Ways::default() }, Ways { full: true, ..Ways::default() }] {
        let files = host(&[("/srv", DIR, ""), ("/srv/a.py", FILE, "old"), ("/srv/b.py", FILE, "old")]);
        let mut p = Project::new(if ways.full { "full" } else { "broken" });
        p.write("a.py", &big);
        p.write("b.py", "newer");
        let mut s = connect_with(&files, "/srv", ways);
        let out = p.upload(&mut s, &["a.py", "b.py"]);
        assert_eq!(out.done, 0);
        assert_eq!(text(&files, "/srv/a.py").unwrap(), "old");
        if ways.full {
            assert_eq!((out.failed.len(), temporary(&files).len()), (2, 0), "the connection goes on");
        } else {
            assert_eq!(out.failed.len(), 1, "nothing else is tried on a broken connection");
        }
        assert!(p.memory.files.is_empty());
        // What a lost connection left there goes with the next upload; a memory that was made up
        // removes nothing else.
        let left = temporary(&files).len();
        assert_eq!((left, p.memory.left.len()), if ways.full { (0, 0) } else { (1, 1) });
        p.memory.save(&p.root).unwrap();
        p.memory = Memory::load(&p.root, &Config::default());
        p.memory.left.extend(["b.py", "../srv/.litebrisk-upload-1", "/srv/.litebrisk-upload-1"].map(String::from));
        files.lock().unwrap().insert("/srv/.litebrisk-upload-1".into(), node(FILE, b""));
        let mut s = connect_with(&files, "/srv", Ways::default());
        assert_eq!(p.upload(&mut s, &["a.py"]).done, 1);
        assert_eq!((temporary(&files), text(&files, "/srv/b.py").as_deref()), (vec!["/srv/.litebrisk-upload-1".to_string()], Some("old")));
        assert!(p.memory.left.is_empty());
    }
}

#[test]
fn a_cancelled_upload_cleans_up() {
    let files = host(&[("/srv", DIR, "")]);
    let mut p = Project::new("cancel");
    p.write("a.py", "x".repeat(100_000));
    let mut s = connect_with(&files, "/srv", Ways::default());
    let items = p.plan(&mut s, Direction::Upload, &["a.py"]);
    let progress = Progress::default();
    progress.cancel();
    let out = s.upload(&p.root, &items, &mut p.memory, &progress);
    assert_eq!((out.done, out.failed.len()), (0, 0));
    let mut from: &[u8] = &[1; 100_000];
    let mut pieces = 0;
    let stopped = s.wire.write_new("/srv/t", &mut from, 0, None, &mut || {
        pieces += 1;
        if pieces > 2 { Err(crate::sftp::Error::Refused("Cancelled".into())) } else { Ok(()) }
    });
    assert!(stopped.is_err());
    s.wire.remove("/srv/t").unwrap();
    assert_eq!(s.wire.stat("/srv/t"), Ok(None), "the connection is still in step");
}

#[test]
fn large_files_both_ways_with_short_reads() {
    let big: String = (0..200_000).map(|i| format!("{i}\r\n")).collect();
    let files = host(&[("/srv", DIR, "")]);
    let mut p = Project::new("large");
    p.write("big.txt", &big);
    let mut s = connect_with(&files, "/srv", Ways { short_reads: Some(5000), ..Ways::default() });
    assert_eq!(p.upload(&mut s, &["big.txt"]).failed, []);
    assert_eq!(text(&files, "/srv/big.txt").unwrap(), big);
    std::fs::remove_file(p.root.join("big.txt")).unwrap();
    let items = p.plan(&mut s, Direction::Download, &["big.txt"]);
    let out = s.download(&p.root, &items, &mut p.memory, &Progress::default());
    assert_eq!((out.done, out.failed), (1, vec![]));
    assert_eq!(p.read("big.txt"), big);
    assert_eq!(s.read("big.txt", 10), Err("big.txt is too large to compare".into()));
}

#[test]
fn download_keeps_what_changed_here_visible() {
    let files = host(&[("/srv", DIR, ""), ("/srv/a.py", FILE, "server"), ("/srv/новое/b.py", FILE, "b"), ("/srv/новое", DIR, "")]);
    let mut p = Project::new("down");
    let mut s = connect_with(&files, "/srv", Ways::default());
    let items = p.plan(&mut s, Direction::Download, &["a.py", "новое/b.py"]);
    assert_eq!(statuses(&items), [Status::New, Status::New]);
    assert_eq!(s.download(&p.root, &items, &mut p.memory, &Progress::default()).done, 2);
    assert_eq!(p.read("a.py"), "server");
    p.write("a.py", "edited here");
    files.lock().unwrap().insert("/srv/a.py".into(), node(FILE, b"edited there"));
    let items = p.plan(&mut s, Direction::Download, &["a.py"]);
    assert_eq!(statuses(&items), [Status::Changed]);
    p.write("a.py", "and once more here");
    assert_eq!(s.download(&p.root, &items, &mut p.memory, &Progress::default()).failed.len(), 1);
    assert_eq!(p.read("a.py"), "and once more here");
}

#[test]
fn a_hostile_listing_stays_in_the_folder() {
    let files = host(&[
        ("/srv", DIR, ""),
        ("/srv/ok.py", FILE, "1"),
        ("/srv/..%2F..%2Fevil.py", FILE, "1"),
        ("/srv/up", LINK, "/"),
        ("/srv/.git", DIR, ""),
        ("/srv/.git/config", FILE, "1"),
        ("/srv/empty", DIR, ""),
    ]);
    let mut p = Project::new("hostile");
    let mut s = connect_with(&files, "/srv", Ways::default());
    let scan = s.list("", &Ignore::default(), &Progress::default()).unwrap();
    assert_eq!(scan.entries.keys().collect::<Vec<_>>(), ["empty", "ok.py", "up"]);
    assert_eq!(scan.unreadable.len(), 1);
    let plan = s.plan(Direction::Download, &p.root, &["../evil.py".into(), "a/../../b".into()], &mut p.memory, &Progress::default()).unwrap();
    assert_eq!((plan.items.len(), plan.blocked.len()), (0, 2));
}

#[test]
fn delete_only_what_was_shown() {
    let files = host(&[("/srv", DIR, ""), ("/srv/a.py", FILE, "1"), ("/srv/b.py", FILE, "1")]);
    let mut p = Project::new("delete");
    let mut s = connect_with(&files, "/srv", Ways::default());
    let shown = crate::Stamp { size: 1, mtime: 1_700_000_000 };
    files.lock().unwrap().insert("/srv/b.py".into(), node(FILE, b"longer now"));
    let out = s.delete(&[("a.py".into(), shown), ("b.py".into(), shown)], &mut p.memory, &Progress::default());
    assert_eq!((out.done, out.failed.len()), (1, 1));
    assert_eq!((text(&files, "/srv/a.py"), text(&files, "/srv/b.py").is_some()), (None, true));
}

#[test]
fn chosen_files_leave_out_what_is_excluded() {
    let p = Project::new("choose");
    for f in ["app.py", ".env", "logs/a.log", ".venv/x.py", "dist/index.html", "web/dist/x.js", "pyproject.toml"] {
        p.write(f, "1");
    }
    let mut cfg = Config::default();
    cfg.excluded.push("*.log".into());
    cfg.excluded.push("dist/secret".into());
    p.write("dist/secret/x", "1");
    let list = |sub: &str| local_files(&p.root, sub, &cfg, &Progress::default()).unwrap().0;
    assert_eq!(list(""), ["app.py", "pyproject.toml", "web/dist/x.js"]);
    assert_eq!(list("dist"), ["dist/index.html"], "a chosen folder is taken, without what is excluded by name");
}

#[test]
fn text_instead_of_sftp_is_explained() {
    let (from_server, mut w) = std::io::pipe().unwrap();
    let (_keep, to_server) = std::io::pipe().unwrap();
    w.write_all(b"Welcome to the server!\n").unwrap();
    let e = Sftp::start(from_server, to_server).err().unwrap().to_string();
    assert!(e.contains("login scripts"), "{e}");
    let (from_server, w) = std::io::pipe().unwrap();
    let (_keep, to_server) = std::io::pipe().unwrap();
    drop(w);
    assert!(Sftp::start(from_server, to_server).is_err());
}

#[test]
fn configuration_and_memory() {
    let p = Project::new("config");
    let ok = Config { host: "me@host:2222".into(), folder: "~/app".into(), ..Config::default() };
    assert_eq!(ok.check(), Ok(()));
    let container = run::ssh::container_host("web", None);
    for (h, f) in [("", "/x"), ("-oProxyCommand=calc", "/x"), ("two words", "/x"), ("h", " "), ("h", "/a/../b"), (&container, "/x")] {
        let c = Config { host: h.into(), folder: f.into(), ..Config::default() };
        assert!(c.check().is_err(), "{h} {f}");
    }
    assert_eq!(Config::load(&p.root), None);
    ok.save(&p.root).unwrap();
    assert_eq!(Config::load(&p.root), Some(ok.clone()));
    p.write("a.py", "1");
    let s = crate::Stamp::local(&p.root.join("a.py")).unwrap().unwrap();
    let mut m = Memory::load(&p.root, &ok);
    m.files.insert("a.py".into(), crate::Pair { local: s, remote: s });
    m.files.insert("gone.py".into(), crate::Pair { local: s, remote: s });
    m.save(&p.root).unwrap();
    assert_eq!(Memory::load(&p.root, &ok).changed_here(&p.root), (vec![], vec!["gone.py".into()]));
    let other = Config { host: "other".into(), ..ok };
    assert!(Memory::load(&p.root, &other).files.is_empty());
    Config::remove(&p.root).unwrap();
    assert_eq!(Config::load(&p.root), None);
}

/// Against OpenSSH's own server where it is installed (it talks over the pipes, no network).
#[test]
fn the_real_sftp_server() {
    let Some(program) = ["C:/Program Files/Git/usr/lib/ssh/sftp-server.exe", "/usr/lib/openssh/sftp-server", "/usr/libexec/openssh/sftp-server"]
        .iter()
        .map(Path::new)
        .find(|p| p.is_file())
    else {
        eprintln!("skipped: no sftp-server here");
        return;
    };
    let mut p = Project::new("real");
    let there = Project::new("real-server");
    let mut child = std::process::Command::new(program)
        .current_dir(&there.root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let mut s = Server::over(stdout, stdin, "~/app dir").unwrap();
    assert!(s.is_missing());
    p.write("пакет/a's b.py", "привет\r\n".repeat(50_000));
    p.write("b.py", "1");
    let names = ["пакет/a's b.py", "b.py"];
    let out = p.upload(&mut s, &names);
    assert_eq!((out.done, out.failed), (2, vec![]));
    p.write("b.py", "22");
    assert_eq!(p.upload(&mut s, &["b.py"]).failed, []);
    assert_eq!(there.read("app dir/b.py"), "22");
    assert_eq!(there.read("app dir/пакет/a's b.py"), p.read("пакет/a's b.py"));
    let scan = s.list("", &Ignore::default(), &Progress::default()).unwrap();
    assert_eq!(scan.entries.keys().collect::<Vec<_>>(), ["b.py", "пакет/a's b.py"]);
    assert_eq!(s.wire.lstat(&s.path("пакет")).unwrap().unwrap().kind, Kind::Dir);
    std::fs::remove_file(p.root.join("b.py")).unwrap();
    let items = p.plan(&mut s, Direction::Download, &["b.py"]);
    assert_eq!(s.download(&p.root, &items, &mut p.memory, &Progress::default()).failed, []);
    assert_eq!(p.read("b.py"), "22");
    drop(s);
    child.wait().unwrap();
}

// --- Browse Remote Host -------------------------------------------------------------------

use crate::browse::{self, Moved};
use crate::copies::{self, Copy, Sent};

const TREE: &[(&str, u32, &str)] = &[
    ("/www", DIR, ""),
    ("/www/Beta.txt", FILE, "b"),
    ("/www/alpha.txt", FILE, "aaa"),
    ("/www/логи", DIR, ""),
    ("/www/логи/app log.txt", FILE, "1\n2\n"),
    ("/www/логи/deep", DIR, ""),
    ("/www/логи/deep/APP.ini", FILE, "x"),
    ("/www/bad%2Fname", FILE, ""),
    ("/www/current", LINK, "/www/логи"),
    ("/www/gone", LINK, "/nowhere"),
];

fn names(s: &mut Server, dir: &str) -> Vec<String> {
    s.entries(dir).unwrap().into_iter().map(|e| if e.is_dir { format!("{}/", e.name) } else { e.name }).collect()
}

#[test]
fn a_folder_is_listed_with_its_links() {
    let mut s = connect(&host(TREE));
    // The name with a slash cannot be asked for again.
    assert_eq!(names(&mut s, "/www"), ["current/", "логи/", "alpha.txt", "Beta.txt", "gone"]);
    let list = s.entries("/www").unwrap();
    assert_eq!((list[0].kind, list[0].to.as_deref()), (Kind::Link, Some("/www/логи")));
    assert_eq!((list[2].size, list[2].mode, list[2].mtime), (3, Some(0o644), 1_700_000_000));
    assert!(s.entries("/nothing").is_err());
    assert_eq!(names(&mut s, "/www/логи"), ["deep/", "app log.txt"], "the connection goes on after an error");
    assert!(s.is_connected());
}

#[test]
fn files_are_found_by_a_part_of_the_name() {
    let files = host(TREE);
    files.lock().unwrap().insert("/www/closed".into(), node(0o040000, b""));
    let mut s = connect(&files);
    let p = Progress::default();
    let found = s.find("/www", "aPP", 100, &p).unwrap();
    let paths: Vec<&str> = found.files.iter().map(|f| f.0.as_str()).collect();
    assert_eq!((paths, found.more, found.unreadable), (vec!["/www/логи/app log.txt", "/www/логи/deep/APP.ini"], false, 1));
    let few = s.find("/www", "", 2, &p).unwrap();
    assert_eq!((few.files.len(), few.more), (2, true));
    assert!(s.find("/www/closed", "a", 9, &p).is_err());
    p.cancel();
    assert!(s.find("/www", "a", 9, &p).is_err());
}

#[test]
fn creating_and_renaming_replace_nothing() {
    for ways in [Ways::default(), Ways { old_rename: true, ..Ways::default() }] {
        let files = host(TREE);
        let mut s = connect_with(&files, "/www", ways);
        s.create("/www/нова тека", true).unwrap();
        s.create("/www/нова тека/empty.py", false).unwrap();
        assert_eq!(text(&files, "/www/нова тека/empty.py").as_deref(), Some(""));
        assert!(s.create("/www/alpha.txt", false).is_err() && s.create("/www/gone", true).is_err());
        assert!(s.rename("/www/Beta.txt", "/www/alpha.txt").is_err());
        assert_eq!(text(&files, "/www/alpha.txt").as_deref(), Some("aaa"));
        s.rename("/www/Beta.txt", "/www/beta 2.txt").unwrap();
        assert_eq!(text(&files, "/www/beta 2.txt").as_deref(), Some("b"));
        s.set_mode("/www/alpha.txt", 0o4750).unwrap();
        assert_eq!(files.lock().unwrap()["/www/alpha.txt"].mode, 0o104750);
        assert!(s.set_mode("/www/nothing", 0o600).is_err());
    }
}

#[test]
fn deleting_takes_the_link_and_not_its_target() {
    let files = host(TREE);
    let mut s = connect(&files);
    let p = Progress::default();
    let paths = ["/www/current", "/www/alpha.txt"].map(String::from);
    assert_eq!(s.count(&["/www/логи".into(), "/www/current".into()], &p).unwrap(), [Some(3), Some(0)]);
    let out = s.delete_all(&paths, &p);
    assert_eq!((out.done, out.failed.len()), (2, 0));
    assert!(text(&files, "/www/логи/deep/APP.ini").is_some());
    let out = s.delete_all(&["/www/логи".into(), "/www/nothing".into()], &p);
    assert_eq!((out.done, out.failed.len()), (1, 1));
    assert!(!files.lock().unwrap().keys().any(|k| k.starts_with("/www/логи")));
    // Something in it cannot be seen: all of it stays.
    let files = host(&[("/a", DIR, ""), ("/a/x", FILE, "x"), ("/a/closed", 0o040000, "")]);
    let mut s = connect(&files);
    assert_eq!(s.count(&["/a".into()], &p).unwrap(), [None]);
    assert_eq!(s.delete_all(&["/a".into()], &p).done, 0);
    assert!(text(&files, "/a/x").is_some());
}

#[test]
fn copying_both_ways_says_what_it_replaces() {
    let files = host(TREE);
    let mut s = connect(&files);
    let p = Progress::default();
    let here = Project::new("moves");
    here.write("up/alpha.txt", "new");
    here.write("up/sub/ж.txt", "ж");
    here.write("логи", "a file, there it is a folder");
    let (moves, blocked) = s.plan_send(&[here.root.join("up"), here.root.join("логи")], "/www", &p).unwrap();
    assert_eq!(moves.iter().map(|m| (m.remote.as_str(), m.over.is_some())).collect::<Vec<_>>(), [("/www/up/alpha.txt", false), ("/www/up/sub/ж.txt", false)]);
    assert_eq!(blocked.len(), 1);
    assert_eq!(s.copy(Direction::Upload, &moves, &p).done, 2);
    assert_eq!(text(&files, "/www/up/sub/ж.txt").as_deref(), Some("ж"));
    let (again, _) = s.plan_send(&[here.root.join("up/alpha.txt")], "/www", &p).unwrap();
    assert!(again[0].over.is_some());
    // Someone writes there between the question and the answer.
    files.lock().unwrap().insert("/www/alpha.txt".into(), node(FILE, b"theirs, longer"));
    let out = s.copy(Direction::Upload, &again, &p);
    assert_eq!((out.done, out.failed.len()), (0, 1));
    assert_eq!(text(&files, "/www/alpha.txt").as_deref(), Some("theirs, longer"));

    let into = here.root.join("down");
    let (moves, blocked) = s.plan_fetch(&["/www/логи".into(), "/www/gone".into(), "/www/Beta.txt".into()], &into, &p).unwrap();
    assert_eq!((moves.len(), blocked.len()), (3, 1));
    assert_eq!(s.copy(Direction::Download, &moves, &p).done, 3);
    assert_eq!((here.read("down/логи/deep/APP.ini"), here.read("down/Beta.txt")), ("x".into(), "b".into()));
    let (again, _) = s.plan_fetch(&["/www/Beta.txt".into()], &into, &p).unwrap();
    assert!(again[0].over.is_some());
    // A name that would lead out of the folder never becomes a file here.
    let hostile = host(&[("/h", DIR, ""), ("/h/..%2F..%2Fevil", FILE, "e"), ("/h/ok", FILE, "o")]);
    let (moves, _) = connect(&hostile).plan_fetch(&["/h".into()], &into, &p).unwrap();
    assert_eq!(moves.iter().map(|m: &Moved| m.local.clone()).collect::<Vec<_>>(), [into.join("h/ok")]);
}

#[test]
fn an_opened_file_is_saved_back_unless_it_changed_there() {
    let files = host(TREE);
    let mut s = connect(&files);
    let p = Progress::default();
    let here = Project::new("copies");
    let there = "/www/логи/app log.txt";
    let open = |s: &mut Server| copies::open(s, &here.root, "me@host", there, 1 << 20, &p);
    let mut c = open(&mut s).unwrap();
    assert_eq!((std::fs::read_to_string(&c.file).unwrap().as_str(), c.is_unsent()), ("1\n2\n", false));
    assert_eq!(c.send(&mut s, false, &p), Ok(Sent::Nothing));
    std::fs::write(&c.file, "1\n2\n3\n").unwrap();
    // The next session knows it by its place alone.
    let mut again = Copy::of(&here.root, &c.file).unwrap();
    assert_eq!(again.place(), format!("me@host:{there}"));
    assert_eq!(again.send(&mut s, false, &p), Ok(Sent::Done));
    assert_eq!(text(&files, there).as_deref(), Some("1\n2\n3\n"));
    assert_eq!(files.lock().unwrap()[there].mode, FILE);
    // Changed there.
    files.lock().unwrap().insert(there.into(), node(FILE, b"theirs"));
    std::fs::write(&again.file, "mine\n").unwrap();
    assert_eq!(again.send(&mut s, false, &p), Ok(Sent::Changed));
    assert_eq!(text(&files, there).as_deref(), Some("theirs"));
    // What was not sent is not lost by opening it again, nor by cleaning up.
    assert_eq!(std::fs::read_to_string(open(&mut s).unwrap().file).unwrap(), "mine\n");
    copies::clean(&here.root, &[]);
    assert!(again.file.is_file());
    assert_eq!(again.send(&mut s, true, &p), Ok(Sent::Done));
    assert_eq!(text(&files, there).as_deref(), Some("mine\n"));
    // Deleted there: also a change.
    files.lock().unwrap().remove(there);
    std::fs::write(&again.file, "mine 2\n").unwrap();
    assert_eq!(again.send(&mut s, false, &p), Ok(Sent::Changed));
    assert_eq!(again.send(&mut s, true, &p), Ok(Sent::Done));
    copies::clean(&here.root, std::slice::from_ref(&again.file));
    assert!(again.file.is_file());
    copies::clean(&here.root, &[]);
    assert!(!again.file.exists() && Copy::of(&here.root, &here.root.join("up")).is_none());
    assert!(copies::open(&mut s, &here.root, "h", there, 3, &p).is_err(), "too large");
    assert!(copies::open(&mut s, &here.root, "h", "/www", 1 << 20, &p).is_err(), "a folder");
}

#[test]
fn a_broken_connection_leaves_the_old_file() {
    let files = host(TREE);
    let mut s = connect_with(&files, "/www", Ways { break_at_write: Some(1), ..Ways::default() });
    let p = Progress::default();
    let here = Project::new("breaks");
    let mut c = copies::open(&mut s, &here.root, "h", "/www/alpha.txt", 1 << 20, &p).unwrap();
    std::fs::write(&c.file, "longer text").unwrap();
    assert!(c.send(&mut s, false, &p).is_err());
    assert!(c.is_unsent());
    assert_eq!(text(&files, "/www/alpha.txt").as_deref(), Some("aaa"));
}

#[test]
fn names_and_permissions() {
    assert_eq!([0o755, 0o644, 0, 0o4755, 0o1777, 0o2640].map(browse::mode_text), ["rwxr-xr-x", "rw-r--r--", "---------", "rwsr-xr-x", "rwxrwxrwt", "rw-r-S---"]);
    assert_eq!(["755", " 0644 ", "4755", "9", "75", "888", "", "07555"].map(browse::parse_mode), [Some(0o755), Some(0o644), Some(0o4755), None, None, None, None, None]);
    assert!(["", ".", "..", "a/b", "a\0"].iter().all(|n| browse::check_name(n).is_err()));
    assert!(["a b", "-rf", "файл", "...", "a\\b"].iter().all(|n| browse::check_name(n).is_ok()));
    assert_eq!([browse::split("/a/b"), browse::split("/a"), browse::split("x")], [("/a", "b"), ("/", "a"), ("", "x")]);
    assert_eq!(browse::child("/", "a"), "/a");
}
