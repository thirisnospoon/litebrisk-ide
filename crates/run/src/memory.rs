//! A search for memory leaks: what a program holds at two moments, and what grew between them,
//! by type and by the line that allocated it (`stacks/memory.py`). A program started here with
//! [`attach`] answers on a socket of this computer; the debugger calls the same module.

use crate::stacks::hook;
use crate::Command;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// `answer(start_over)` replies with the hex of what [`parse`] reads.
pub const MODULE: &str = include_str!("stacks/memory.py");
pub const NAME: &str = "_litebrisk_ide_memory_search";
const VAR: &str = "LITEBRISK_IDE_MEMORY";
const CONNECT: Duration = Duration::from_secs(2);
/// Looking at millions of objects takes seconds.
const ANSWER: Duration = Duration::from_secs(120);
const MAX_ANSWER: u64 = 64 << 20;

/// How many, and their bytes.
type Amount = (i64, i64);

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Snapshot {
    pub pid: u32,
    /// Allocations were traced since an earlier snapshot: `lines` has them.
    traced: bool,
    /// Strings and numbers are counted too.
    all: bool,
    types: BTreeMap<String, Amount>,
    /// (file, line, bytes, how many).
    lines: Vec<(String, usize, i64, i64)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Growth {
    /// The type, how many more there are and their bytes; the most bytes first.
    pub types: Vec<(String, Amount)>,
    /// The file, its line (1-based), how many objects made there since are still alive and their
    /// bytes; the most bytes first.
    pub lines: Vec<(String, usize, Amount)>,
    pub bytes: i64,
    /// The program has too many objects to count strings and numbers.
    pub partial: bool,
}

pub fn parse(json: &str) -> Option<Snapshot> {
    serde_json::from_str(json).ok()
}

/// What grew from `before` to `after`. Processes that are in one of them only are left out.
pub fn growth(before: &[Snapshot], after: &[Snapshot]) -> Growth {
    let mut types: HashMap<&str, Amount> = HashMap::new();
    let mut lines: HashMap<(&str, usize), Amount> = HashMap::new();
    let mut out = Growth::default();
    let add = |to: &mut Amount, by: Amount| *to = (to.0 + by.0, to.1 + by.1);
    for (b, a) in after.iter().filter_map(|a| Some((before.iter().find(|b| b.pid == a.pid)?, a))) {
        for (name, now) in &a.types {
            let was = b.types.get(name).copied().unwrap_or_default();
            add(types.entry(name).or_default(), (now.0 - was.0, now.1 - was.1));
        }
        for (file, line, size, count) in a.lines.iter().filter(|_| a.traced) {
            add(lines.entry((file, *line)).or_default(), (*count, *size));
            out.bytes += size;
        }
        out.partial |= !(a.all && b.all);
    }
    out.types = types.into_iter().filter(|(_, by)| by.0 > 0 && by.1 >= 0).map(|(n, by)| (n.to_string(), by)).collect();
    out.types.sort_by(|a, b| b.1 .1.cmp(&a.1 .1).then_with(|| a.0.cmp(&b.0)));
    out.lines = lines.into_iter().map(|((f, l), by)| (f.to_string(), l, by)).collect();
    out.lines.sort_by(|a, b| b.2 .1.cmp(&a.2 .1).then_with(|| (&a.0, a.1).cmp(&(&b.0, b.1))));
    out
}

/// The program `cmd` starts can be asked for snapshots.
pub fn attach(cmd: &mut Command) -> std::io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    forget(cmd);
    hook::put_on_path(cmd)?;
    let dir = hook::folder().join("memory").join(format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    // One left by an earlier IDE with this process id.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    cmd.env.insert(VAR.into(), dir.display().to_string());
    Ok(())
}

/// The folder where the processes of the run say how to ask them.
pub fn folder(cmd: &Command) -> Option<PathBuf> {
    cmd.env.get(VAR).map(PathBuf::from).filter(|d| d.parent() == Some(&hook::folder().join("memory")))
}

pub(crate) fn forget(cmd: &Command) {
    if let Some(dir) = folder(cmd) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Asks each process of a run that still answers. `first`: allocations are traced from now on.
pub fn ask(folder: &Path, first: bool) -> Vec<Snapshot> {
    let notes = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "port"));
    notes.filter_map(|p| ask_one(&std::fs::read_to_string(p).ok()?, first).ok()?).collect()
}

fn ask_one(note: &str, first: bool) -> std::io::Result<Option<Snapshot>> {
    let Some((port, token)) = note.trim().split_once(' ').and_then(|(p, t)| Some((p.parse::<u16>().ok()?, t))) else { return Ok(None) };
    let mut s = TcpStream::connect_timeout(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into(), CONNECT)?;
    s.set_read_timeout(Some(ANSWER))?;
    s.write_all(format!("{token} {}\n", if first { "first" } else { "again" }).as_bytes())?;
    let mut reply = String::new();
    s.take(MAX_ANSWER).read_to_string(&mut reply)?;
    Ok(parse(&reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_grew() {
        let s = |pid, traced, types: &[(&str, i64, i64)], lines: &[(&str, usize, i64, i64)]| Snapshot {
            pid,
            traced,
            all: pid != 3,
            types: types.iter().map(|t| (t.0.to_string(), (t.1, t.2))).collect(),
            lines: lines.iter().map(|l| (l.0.to_string(), l.1, l.2, l.3)).collect(),
        };
        let before = [s(1, false, &[("dict", 5, 500), ("shop.Order", 1, 48), ("list", 9, 90)], &[]), s(2, false, &[], &[])];
        let after = [s(1, true, &[("dict", 7, 700), ("shop.Order", 101, 4848), ("list", 2, 20), ("ї.Нова", 1, 10)], &[("a.py", 3, 100, 2), ("b.py", 9, 4800, 100)]), s(4, true, &[("x", 5, 5)], &[("c.py", 1, 1, 1)])];
        let g = growth(&before, &after);
        let t = |n: &str, c, b| (n.to_string(), (c, b));
        assert_eq!(g.types, [t("shop.Order", 100, 4800), t("dict", 2, 200), t("ї.Нова", 1, 10)]);
        assert_eq!(g.lines, [("b.py".into(), 9, (100, 4800)), ("a.py".into(), 3, (2, 100))]);
        assert_eq!((g.bytes, g.partial), (4900, false));
        assert_eq!(growth(&[], &after), Growth::default());
        assert_eq!(parse("oops"), None);
    }

    #[test]
    fn a_running_program_tells_what_it_keeps() {
        platform::dirs::use_test_config_dir();
        let dir = std::env::temp_dir().join(format!("litebrisk memory ї-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let code = "import sys\n\n\nclass Order:\n    def __init__(self, n):\n        self.note = 'order %d' % n\n\n\nkept = []\nprint('up', flush=True)\nfor line in sys.stdin:\n    for i in range(1000):\n        kept.append(Order(i))\n    gone = [Order(i) for i in range(1000)]\n    del gone\n    print('done', flush=True)\n";
        std::fs::write(dir.join("app.py"), code).unwrap();
        let mut cmd = Command { program: "python".into(), args: vec!["app.py".into()], cwd: dir.clone(), env: Default::default() };
        attach(&mut cmd).unwrap();
        let notes = folder(&cmd).unwrap();
        let started = platform::process::command(&cmd.program).args(&cmd.args).current_dir(&dir).envs(&cmd.env).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn();
        let Ok(mut child) = started else { return platform::skip_test("python", "a_running_program_tells_what_it_keeps") };
        let (mut to, mut from) = (child.stdin.take().unwrap(), std::io::BufReader::new(child.stdout.take().unwrap()));
        let mut wait = |want: &str| {
            let mut line = String::new();
            std::io::BufRead::read_line(&mut from, &mut line).unwrap();
            assert_eq!(line.trim(), want);
        };
        wait("up");
        let before = ask(&notes, true);
        assert_eq!(before.len(), 1);
        to.write_all(b"go\n").unwrap();
        wait("done");
        let g = growth(&before, &ask(&notes, false));
        let orders = g.types.iter().find(|t| t.0 == "__main__.Order").unwrap_or_else(|| panic!("{:?}", g.types));
        assert_eq!(orders.1 .0, 1000);
        assert!(g.types.iter().any(|t| t.0 == "str" && t.1 .0 >= 1000), "{:?}", g.types);
        let line = g.lines.iter().find(|l| l.0.ends_with("app.py") && l.1 == 6).unwrap_or_else(|| panic!("{:?}", g.lines));
        assert!((1000..1100).contains(&line.2 .0), "{line:?}");
        // Another program cannot ask without the token.
        let port = std::fs::read_to_string(std::fs::read_dir(&notes).unwrap().next().unwrap().unwrap().path()).unwrap();
        assert_eq!(ask_one(&format!("{} {}", port.split(' ').next().unwrap(), "0".repeat(32)), false).unwrap(), None);
        // Over from here: nothing new since.
        let again = ask(&notes, true);
        assert!(growth(&again, &ask(&notes, false)).types.iter().all(|t| t.0 != "__main__.Order"));
        drop(to);
        child.wait().unwrap();
        assert!(ask(&notes, false).is_empty(), "the program has ended");
        forget(&cmd);
        assert!(!notes.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
