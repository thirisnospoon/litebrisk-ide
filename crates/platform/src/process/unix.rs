//! Every child starts in a process group of its own (`setpgid`), so stopping it signals its
//! whole tree, and the adopted groups are ended when Litebrisk IDE exits ([`end_all`]).

use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::sync::Mutex;

/// Process groups of adopted children (each leader's pid is its group's id).
static GROUPS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

pub fn no_window(c: &mut Command) -> &mut Command {
    c.process_group(0)
}

pub fn harden_dll_search() {}

pub fn adopt(child: &Child) {
    adopt_pid(child.id());
}

pub fn adopt_pid(pid: u32) {
    let mut g = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|&p| alive(p));
    g.push(pid);
}

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

/// Signals the group led by `pid`, and only when `pid` really leads a group of its own: a
/// child left in Litebrisk IDE's group must not take Litebrisk IDE with it.
fn signal_group(pid: u32, sig: libc::c_int) {
    let pid = pid as libc::pid_t;
    // SAFETY: plain syscalls on a pid the caller owns.
    unsafe {
        if pid > 1 && libc::getpgid(pid) == pid && pid != libc::getpgrp() {
            libc::kill(-pid, sig);
        }
    }
}

pub fn has_open(pid: u32, fd: u32, file: &std::path::Path) -> bool {
    if !std::path::Path::new("/proc/self/fd").exists() {
        return true;
    }
    std::fs::read_link(format!("/proc/{pid}/fd/{fd}")).is_ok_and(|f| crate::fs::same_path(&f, file))
}

pub fn signal(pid: u32, number: i32) -> std::io::Result<()> {
    let pid = libc::pid_t::try_from(pid).ok().filter(|p| *p > 1).ok_or(std::io::ErrorKind::InvalidInput)?;
    // SAFETY: a plain syscall on one process (never a group: the pid is positive).
    match unsafe { libc::kill(pid, number) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

pub fn kill_tree(child: &mut Child) {
    signal_group(child.id(), libc::SIGKILL);
}

/// The child of a terminal is a session leader on its PTY: its group goes. SIGHUP first, as
/// a closed terminal sends, then SIGKILL for what ignores it.
pub fn kill_pid_tree(pid: u32) {
    signal_group(pid, libc::SIGHUP);
    signal_group(pid, libc::SIGKILL);
}

/// Ends every adopted group; called as Litebrisk IDE exits.
pub fn end_all() {
    let groups = std::mem::take(&mut *GROUPS.lock().unwrap_or_else(|e| e.into_inner()));
    for pid in groups {
        signal_group(pid, libc::SIGKILL);
    }
}

pub fn live_children() -> Option<u32> {
    let mut g = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|&p| alive(p));
    (!g.is_empty()).then_some(g.len() as u32)
}

pub fn memory() -> Option<(u64, u64)> {
    memory_of(std::process::id())
}

/// From `/proc` on Linux; empty elsewhere.
pub fn processes() -> Vec<super::ProcessInfo> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            // `pid (comm) state ppid …`; comm may hold spaces and parentheses.
            let (head, rest) = stat.rsplit_once(')')?;
            let name = head.split_once('(')?.1.to_string();
            let parent = rest.split_whitespace().nth(1)?.parse().ok()?;
            Some(super::ProcessInfo { pid, parent, name, working_set: memory_of(pid).map_or(0, |m| m.0) })
        })
        .collect()
}

pub fn started_here(all: &[super::ProcessInfo]) -> Vec<super::ProcessInfo> {
    let roots: Vec<u32> = GROUPS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut out: Vec<super::ProcessInfo> = all.iter().filter(|p| roots.contains(&p.pid)).cloned().collect();
    for root in &roots {
        for p in super::descendants(all, *root) {
            if !out.iter().any(|o| o.pid == p.pid) {
                out.push(p);
            }
        }
    }
    out
}

/// `VmRSS` and `RssAnon` of `/proc/<pid>/status`.
pub fn memory_of(pid: u32) -> Option<(u64, u64)> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kb = |key: &str| status.lines().find_map(|l| l.strip_prefix(key)?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()).map(|k| k * 1024);
    Some((kb("VmRSS:")?, kb("RssAnon:").unwrap_or(0)))
}

/// From the process's start in `/proc/<pid>/stat` (clock ticks after boot) and the boot time
/// in `/proc/stat`.
pub fn start_unix_ms(child: &Child) -> Option<u64> {
    let ticks = started(child.id())?;
    let boot: u64 = std::fs::read_to_string("/proc/stat").ok()?.lines().find_map(|l| l.strip_prefix("btime "))?.trim().parse().ok()?;
    // SAFETY: sysconf has no preconditions.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    (hz > 0).then(|| boot * 1000 + ticks * 1000 / hz as u64)
}

/// Clock ticks after boot, from `/proc/<pid>/stat`. A process that has ended and waits for
/// its parent to notice has none.
pub fn started(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The fields after `comm` start with field 3, the state; the start is field 22.
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    if fields.next()? == "Z" {
        return None;
    }
    fields.nth(18)?.parse().ok()
}

pub fn exit_code(status: std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.code().or_else(|| status.signal().map(|s| 128 + s))
}

pub fn has_window(_: u32) -> bool {
    false
}

/// From `/proc/self` on Linux; `None` elsewhere.
pub fn resources() -> Option<super::Resources> {
    let handles = std::fs::read_dir("/proc/self/fd").ok()?.count() as u32;
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let threads = status.lines().find_map(|l| l.strip_prefix("Threads:")).and_then(|v| v.trim().parse().ok())?;
    Some(super::Resources { handles, threads, gdi: 0, user: 0 })
}
