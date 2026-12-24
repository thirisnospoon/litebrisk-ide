use super::*;
use crate::unpack::make_link;
use std::path::PathBuf;

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("litebrisk archive \u{444} {name} {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}

static NO: AtomicBool = AtomicBool::new(false);

fn make_zip(path: &Path, files: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(File::create(path).unwrap());
    for (name, bytes) in files {
        let o = zip::write::SimpleFileOptions::default();
        if name.ends_with('/') {
            z.add_directory(*name, o).unwrap();
        } else {
            z.start_file(*name, o).unwrap();
            z.write_all(bytes).unwrap();
        }
    }
    z.finish().unwrap();
}

fn tar_block(name: &[u8], size: u64, flag: u8) -> Vec<u8> {
    let mut b = vec![0u8; 512];
    b[..name.len()].copy_from_slice(name);
    b[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    b[156] = flag;
    b[257..263].copy_from_slice(b"ustar\0");
    b[148..156].fill(b' ');
    let sum: u32 = b.iter().map(|b| u32::from(*b)).sum();
    b[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    b
}

fn tar_entry(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if name.len() > 100 {
        out.extend(tar_block(b"././@LongLink", name.len() as u64 + 1, b'L'));
        let mut n = name.as_bytes().to_vec();
        n.resize((name.len() + 1).next_multiple_of(512), 0);
        out.extend(n);
    }
    out.extend(tar_block(&name.as_bytes()[..name.len().min(100)], bytes.len() as u64, b'0'));
    let mut b = bytes.to_vec();
    b.resize(bytes.len().next_multiple_of(512), 0);
    out.extend(b);
    out
}

fn gz(bytes: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

fn names(l: &Listing) -> Vec<&str> {
    l.entries.iter().map(|e| e.name.as_str()).collect()
}

#[test]
fn a_zip_is_listed_read_and_searched() {
    let d = dir("zip");
    let p = d.0.join("пакет.whl");
    make_zip(&p, &[("pkg/", b""), ("pkg/a.py", b"import os\nVALUE = 1\n"), ("pkg/дані.txt", "Привіт, value\n".as_bytes()), ("pic.bin", b"\0value")]);
    let l = list(&p, &NO).unwrap();
    assert_eq!(names(&l), ["pkg", "pkg/a.py", "pkg/дані.txt", "pic.bin"]);
    assert_eq!((l.entries[0].kind, l.entries[1].size, l.more), (Kind::Dir, 20, 0));
    assert_eq!(read(&p, 1, 1000, &NO).unwrap(), b"import os\nVALUE = 1\n");
    assert_eq!(read(&p, 1, 5, &NO), Err(Error::TooLarge));
    let (hits, left_out) = search(&p, "Value", 10, &NO).unwrap();
    assert_eq!(hits.iter().map(|h| (h.name.as_str(), h.line, h.text.as_str())).collect::<Vec<_>>(), [("pkg/a.py", 1, "VALUE = 1"), ("pkg/дані.txt", 0, "Привіт, value")]);
    assert!(!left_out);
    assert_eq!(search(&p, "value", 1, &NO).unwrap().0.len(), 1);
    assert!(search(&p, "", 10, &NO).unwrap().0.is_empty());
    assert_eq!(list(&p, &AtomicBool::new(true)).unwrap_err(), Error::Cancelled);
}

#[test]
fn tars_are_listed_read_and_searched() {
    let d = dir("tar");
    let long = format!("deep/{}/файл.txt", "x".repeat(150));
    let mut bytes = tar_block("top/".as_bytes(), 0, b'5');
    bytes.extend(tar_entry("top/a.txt", b"one\ntwo needle\n"));
    bytes.extend(tar_entry(&long, b"needle"));
    bytes.extend(tar_block(b"top/link", 0, b'2'));
    // A pax record names the next entry.
    let record = "24 path=шлях/б.txt\n";
    assert_eq!(record.len(), 24);
    bytes.extend(tar_block(b"PaxHeader", 24, b'x'));
    let mut r = record.as_bytes().to_vec();
    r.resize(512, 0);
    bytes.extend(r);
    bytes.extend(tar_entry("short", b"pax"));
    let whole = bytes.len();
    bytes.extend([0; 1024]);
    for (name, data) in [("a.tar", bytes.clone()), ("a.tar.gz", gz(&bytes)), ("noend.tar", bytes[..whole].to_vec())] {
        let p = d.0.join(name);
        std::fs::write(&p, data).unwrap();
        let l = list(&p, &NO).unwrap();
        assert_eq!(names(&l), ["top", "top/a.txt", &long, "top/link", "шлях/б.txt"], "{name}");
        assert_eq!(l.entries[3].kind, Kind::Link);
        assert_eq!(read(&p, 2, 100, &NO).unwrap(), b"needle");
        assert_eq!(read(&p, 4, 100, &NO).unwrap(), b"pax");
        assert_eq!(read(&p, 1, 3, &NO), Err(Error::TooLarge));
        assert_eq!(search(&p, "NEEDLE", 10, &NO).unwrap().0.len(), 2);
    }
    // Cut in an entry: what came before is shown, and why it ends.
    let p = d.0.join("cut.tar");
    std::fs::write(&p, &bytes[..1024 + 200]).unwrap();
    let l = list(&p, &NO).unwrap();
    assert_eq!(names(&l), ["top", "top/a.txt"]);
    assert!(l.broken.is_some());
}

#[test]
fn broken_and_strange_files_are_errors() {
    let d = dir("broken");
    let p = d.0.join("x.zip");
    for bytes in [&b""[..], b"PK\x03\x04", b"not an archive at all", &[0xff; 600]] {
        for name in ["x.zip", "x.tar", "x.tar.gz"] {
            let p = d.0.join(name);
            std::fs::write(&p, bytes).unwrap();
            if let Ok(l) = list(&p, &NO) {
                assert!(l.entries.is_empty(), "{name}: {bytes:?}");
            }
            assert!(read(&p, 0, 10, &NO).is_err());
        }
    }
    assert!(matches!(list(&d.0.join("none.zip"), &NO), Err(Error::Io(_))));
    // An entry that says it is longer than any file.
    let mut b = tar_block(b"a", 0, b'0');
    b[124..136].fill(0xff);
    b[148..156].fill(b' ');
    let sum: u32 = b.iter().map(|b| u32::from(*b)).sum();
    b[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    std::fs::write(d.0.join("huge.tar"), &b).unwrap();
    assert!(list(&d.0.join("huge.tar"), &NO).is_err());
    // A zip cut in its middle.
    make_zip(&p, &[("a.txt", &[b'a'; 5000])]);
    let whole = std::fs::read(&p).unwrap();
    std::fs::write(&p, &whole[..whole.len() / 2]).unwrap();
    assert!(list(&p, &NO).is_err());
}

/// The size a zip's headers give for its first entry, changed.
fn lie_about_size(path: &Path, size: u32) {
    let mut b = std::fs::read(path).unwrap();
    let central = b.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    b[central + 24..central + 28].copy_from_slice(&size.to_le_bytes());
    b[22..26].copy_from_slice(&size.to_le_bytes());
    std::fs::write(path, b).unwrap();
}

#[test]
fn what_unpacks_to_more_than_it_says_stops() {
    let d = dir("bomb");
    let p = d.0.join("bomb.zip");
    make_zip(&p, &[("a.txt", &vec![b'a'; 40 << 20])]);
    assert!(std::fs::metadata(&p).unwrap().len() < 100_000);
    assert_eq!(read(&p, 0, 1 << 20, &NO), Err(Error::TooLarge));
    lie_about_size(&p, 10);
    assert_eq!(list(&p, &NO).unwrap().entries[0].size, 10);
    assert_eq!(read(&p, 0, 1 << 30, &NO), Err(Error::TooLarge));
    assert_eq!(search(&p, "a", 10, &NO).unwrap(), (vec![], true));
    let to = d.0.join("out");
    std::fs::create_dir_all(&to).unwrap();
    assert_eq!(unpack(&p, &to, 1 << 20), Err(Error::TooLarge));
    assert!(std::fs::metadata(to.join("a.txt")).unwrap().len() <= 1 << 20);
}

#[test]
fn names_that_lead_out_are_shown_and_never_followed() {
    let d = dir("names");
    let p = d.0.join("evil.zip");
    make_zip(&p, &[("../../evil.txt", b"x"), ("/etc/passwd", b"x"), ("a\\b\u{7}.txt", b"x"), ("con", b"x"), ("ok.txt", b"x")]);
    let l = list(&p, &NO).unwrap();
    assert_eq!(names(&l)[..3], ["../../evil.txt", "/etc/passwd", "a/b\u{fffd}.txt"]);
    assert_eq!((file_name("../../evil.txt"), file_name("a/.."), file_name("")), ("evil.txt".into(), "file".into(), "file".into()));
    if cfg!(windows) {
        assert_eq!((file_name("con"), file_name("a:b"), file_name("x. ")), ("file".into(), "file".into(), "file".into()));
    }
    assert!(file_name(&shown("invoice\u{202e}txt.exe")).contains('\u{fffd}'));
    let to = d.0.join("in").join("out");
    std::fs::create_dir_all(&to).unwrap();
    assert!(matches!(unpack(&p, &to, 1 << 20), Err(Error::Broken(_))));
    assert!(!d.0.join("evil.txt").exists());
    let t = Tree::new(&l.entries);
    assert_eq!(t.nodes.iter().filter(|n| n.name == "..").count(), 2);
}

#[test]
fn links_stay_in_the_folder() {
    let d = dir("links");
    let to = d.0.join("sub").join("link");
    std::fs::create_dir_all(d.0.join("sub")).unwrap();
    for bad in ["../../x", "/etc/passwd", "../a/../../x", "../a/../x"] {
        assert!(make_link(&to, bad, &d.0).is_err(), "{bad}");
    }
    assert!(make_link(&to, "../a.txt", &d.0).is_ok());
    // A link to the folder itself, one out through it, and one made through that.
    #[cfg(unix)]
    {
        make_link(&d.0.join("here"), ".", &d.0).unwrap();
        assert!(make_link(&d.0.join("here").join("up"), "..", &d.0).is_err());
    }
}

#[test]
fn tars_are_unpacked_with_their_names() {
    let d = dir("unpack");
    let mut bytes = tar_block("проєкт/".as_bytes(), 0, b'5');
    bytes.extend(tar_entry("проєкт/мій файл.txt", b"needle"));
    let mut hard = tar_block("same.txt".as_bytes(), 0, b'1');
    let target = "проєкт/мій файл.txt".as_bytes();
    hard[157..157 + target.len()].copy_from_slice(target);
    hard[148..156].fill(b' ');
    let sum: u32 = hard.iter().map(|b| u32::from(*b)).sum();
    hard[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    bytes.extend(hard);
    let p = d.0.join("архів.tar.gz");
    std::fs::write(&p, gz(&bytes)).unwrap();
    let to = d.0.join("out");
    unpack(&p, &to, 6).unwrap();
    assert_eq!(std::fs::read(to.join("проєкт").join("мій файл.txt")).unwrap(), b"needle");
    assert_eq!(std::fs::read(to.join("same.txt")).unwrap(), b"needle");
    assert_eq!(unpack(&p, &d.0.join("small"), 5), Err(Error::TooLarge));
    for bad in ["../out.txt", "/etc/x", "a/../../x"] {
        std::fs::write(&p, tar_entry(bad, b"x")).unwrap();
        assert!(matches!(unpack(&p, &d.0.join("in").join("deep"), 100), Err(Error::Broken(_))), "{bad}");
    }
    assert!(!d.0.join("in").join("out.txt").exists());
}

#[test]
fn the_tree() {
    let entry = |at: usize, name: &str| Entry { at, name: name.into(), kind: if name.ends_with('/') { Kind::Dir } else { Kind::File }, size: 0, locked: false };
    let list: Vec<Entry> = ["p-1/", "p-1/b.txt", "p-1/A.txt", "p-1/src/x.py", "p-1/src/x.py", "", "./"].iter().enumerate().map(|(i, n)| entry(i, n)).collect();
    let t = Tree::new(&list);
    let show = |open: &dyn Fn(usize) -> bool| t.rows(open).iter().map(|i| format!("{}{}", " ".repeat(t.nodes[*i].depth - 1), t.nodes[*i].name)).collect::<Vec<_>>();
    assert_eq!(show(&|_| false), ["p-1"]);
    let first = t.first_open();
    assert_eq!(show(&|i| first.contains(&i)), ["p-1", " src", " A.txt", " b.txt"]);
    assert_eq!(show(&|_| true), ["p-1", " src", "  x.py", "  x.py", " A.txt", " b.txt"]);
    // A name of ten thousand folders.
    let t = Tree::new(&[entry(0, &"a/".repeat(10_000)), entry(1, &format!("{}z", "b/".repeat(10_000)))]);
    assert!(t.nodes.iter().all(|n| n.depth <= 48));
    assert!(Tree::new(&[]).rows(|_| true).is_empty());
}

/// The programs of the system that write other archives out as a tar.
#[test]
fn archives_read_through_the_system() {
    let d = dir("система");
    std::fs::write(d.0.join("a b.txt"), "needle\n").unwrap();
    let tar = if cfg!(windows) { PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/tar.exe") } else { "tar".into() };
    let kinds: &[(&str, &str)] = if cfg!(windows) { &[("x.tar.bz2", "-cjf"), ("x.tar.xz", "-cJf"), ("x.7z", "-caf")] } else { &[("x.tar.bz2", "-cjf"), ("x.tar.xz", "-cJf")] };
    for (name, how) in kinds {
        let p = d.0.join(name);
        // In the folder: the program of Windows takes no path with these letters.
        let made = std::process::Command::new(&tar).current_dir(&d.0).args([how, name, "a b.txt"]).output();
        if !made.is_ok_and(|o| o.status.success()) {
            eprintln!("{name} cannot be made here: not tried");
            continue;
        }
        assert!(is_readable(&p));
        let l = list(&p, &NO).unwrap();
        assert_eq!(names(&l), ["a b.txt"], "{name}");
        assert_eq!(read(&p, l.entries[0].at, 100, &NO).unwrap(), std::fs::read(d.0.join("a b.txt")).unwrap(), "{name}");
        assert_eq!(search(&p, "needle", 5, &NO).unwrap().0.len(), 1);
        assert!(matches!(unpack(&p, &d.0, 100), Err(Error::Unsupported(_))));
        // Cut in half, the program fails: that is not an empty archive.
        let whole = std::fs::read(&p).unwrap();
        std::fs::write(&p, &whole[..whole.len() / 2]).unwrap();
        assert!(list(&p, &NO).map_or(true, |l| l.broken.is_some()), "{name}");
    }
}
