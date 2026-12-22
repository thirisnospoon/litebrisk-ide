//! From `/proc` on Linux. Elsewhere only whether the port is taken is known.

use super::{Holder, PortProcess};
use std::time::Duration;

const LISTEN: &str = "0A";

pub fn holder(port: u16) -> Option<Holder> {
    let tables: Vec<String> = ["/proc/net/tcp", "/proc/net/tcp6"].iter().filter_map(|t| std::fs::read_to_string(t).ok()).collect();
    if tables.is_empty() {
        let taken = ["127.0.0.1", "::1"].iter().any(|h| {
            let Ok(ip) = h.parse::<std::net::IpAddr>() else { return false };
            std::net::TcpStream::connect_timeout(&(ip, port).into(), Duration::from_millis(300)).is_ok()
        });
        return taken.then_some(Holder::Unknown);
    }
    let sockets: Vec<String> = tables.iter().flat_map(|t| listening(t, port)).map(|inode| format!("socket:[{inode}]")).collect();
    if sockets.is_empty() {
        return None;
    }
    // The folders of other users' processes cannot be read, so those are not found.
    let found = crate::process::processes().into_iter().find(|p| {
        std::fs::read_dir(format!("/proc/{}/fd", p.pid))
            .is_ok_and(|fds| fds.flatten().any(|fd| std::fs::read_link(fd.path()).is_ok_and(|l| l.to_str().is_some_and(|l| sockets.iter().any(|s| s == l)))))
    });
    Some(found.map_or(Holder::Unknown, |p| {
        let started = stoppable(p.pid).filter(|_| !super::forwards(&p.name));
        Holder::Process(PortProcess { pid: p.pid, name: p.name, stoppable: started.is_some(), started: started.unwrap_or(0) })
    }))
}

/// The inodes of the sockets listening on `port` in the text of `/proc/net/tcp`:
/// `sl local_address rem_address st tx:rx tr:when retrnsmt uid timeout inode …`.
fn listening(table: &str, port: u16) -> Vec<&str> {
    let port = format!(":{port:04X}");
    table
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.get(1)?.ends_with(&port) && *f.get(3)? == LISTEN).then(|| f.get(9).copied()).flatten()
        })
        .collect()
}

/// When `pid` started, if it is a process of the current user (and not this one).
fn stoppable(pid: u32) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    if pid <= 1 || pid == std::process::id() {
        return None;
    }
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    if std::fs::metadata(format!("/proc/{pid}")).ok()?.uid() != me {
        return None;
    }
    crate::process::started(pid)
}

/// SIGTERM, as `kill` sends, then SIGKILL for what ignores it.
pub fn stop(p: &PortProcess) -> bool {
    let running = || crate::process::started(p.pid) == Some(p.started);
    if stoppable(p.pid) != Some(p.started) {
        return false;
    }
    for (signal, polls) in [(libc::SIGTERM, 30), (libc::SIGKILL, 20)] {
        // SAFETY: a plain signal to a process of the user, checked just above.
        unsafe { libc::kill(p.pid as libc::pid_t, signal) };
        for _ in 0..polls {
            if !running() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_socket_table() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
                 0: 0100007F:1F40 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 41234 1 0 100 0 0 10 0\n\
                 1: 0100007F:1F40 0100007F:C001 01 00000000:00000000 00:00000000 00000000  1000        0 41235 1 0 20 4 30 10 -1\n\
                 2: 00000000:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 900 1 0 100 0 0 10 0\n";
        assert_eq!(super::listening(t, 8000), ["41234"]);
        assert_eq!(super::listening(t, 22), ["900"]);
        assert!(super::listening(t, 80).is_empty());
    }
}
