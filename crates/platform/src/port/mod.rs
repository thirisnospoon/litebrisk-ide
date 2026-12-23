//! Which process listens on a TCP port of this machine, and ending it at the user's request.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Process(PortProcess),
    /// Something listens there, but not which process: it runs as another user, or the
    /// system does not tell.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortProcess {
    pub pid: u32,
    /// The executable's file name.
    pub name: String,
    /// It runs as the current user and is neither the system's, nor this program, nor a
    /// forwarder that holds the ports of many containers. Only such a process can be stopped.
    pub stoppable: bool,
    /// When it started, in the system's own units: a pid used again by another process has
    /// another start.
    started: u64,
}

/// Programs that hold a port for a container or a WSL distribution: ending one would take
/// down Docker or WSL, not the server behind the port.
const FORWARDERS: &[&str] = &["com.docker.backend", "vpnkit", "wslrelay", "wslhost", "docker-proxy", "rootlessport"];

fn forwards(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    FORWARDERS.contains(&name.strip_suffix(".exe").unwrap_or(&name))
}

/// Who listens on `port`; `None` when nobody does. It reads tables of the system and may
/// take some milliseconds: not for the UI thread.
pub fn holder(port: u16) -> Option<Holder> {
    sys::holder(port)
}

/// Ends `p` and what it started. False when it may not be stopped, is not the process it was
/// when [`holder`] found it, or is still there after some seconds: not for the UI thread.
pub fn stop(p: &PortProcess) -> bool {
    p.stoppable && sys::stop(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_found_and_not_offered() {
        let Ok(l) = std::net::TcpListener::bind("127.0.0.1:0") else { return };
        let port = l.local_addr().unwrap().port();
        match holder(port) {
            Some(Holder::Process(p)) => {
                assert_eq!(p.pid, std::process::id());
                assert!(!p.stoppable && !p.name.is_empty(), "{p:?}");
                assert!(!stop(&p));
            }
            // Where the system does not tell.
            other => assert!(other == Some(Holder::Unknown) && !cfg!(any(windows, target_os = "linux")), "{other:?}"),
        }
        drop(l);
        // On Unix a process that another test starts right now holds the socket until its exec.
        let free = (0..100).any(|_| {
            let none = holder(port).is_none();
            if !none {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            none
        });
        assert!(free, "{:?}", holder(port));
    }

    #[test]
    fn ipv6_is_looked_at_too() {
        let Ok(l) = std::net::TcpListener::bind("[::1]:0") else { return };
        assert!(holder(l.local_addr().unwrap().port()).is_some());
    }

    #[test]
    fn forwarders_are_known_by_name() {
        assert!(forwards("com.docker.backend.exe") && forwards("wslrelay.exe") && forwards("docker-proxy"));
        assert!(!forwards("python.exe"));
    }

    /// A server of the current user is found by its port, stopped once, and not found again.
    #[test]
    fn stops_the_server_it_found() {
        const SERVER: &str = "import socket, time\ns = socket.create_server(('127.0.0.1', 0))\nprint(s.getsockname()[1], flush=True)\ntime.sleep(60)";
        let python = if cfg!(windows) { "python" } else { "python3" };
        let spawned = crate::process::command(python).args(["-c", SERVER]).stdout(std::process::Stdio::piped()).spawn();
        let Ok(mut child) = spawned else {
            crate::skip_test("python", "stops_the_server_it_found");
            return;
        };
        let mut line = String::new();
        let _ = std::io::BufRead::read_line(&mut std::io::BufReader::new(child.stdout.take().unwrap()), &mut line);
        let Ok(port) = line.trim().parse::<u16>() else {
            let _ = child.kill();
            crate::skip_test("python", "stops_the_server_it_found");
            return;
        };
        let found = holder(port);
        if let Some(Holder::Process(p)) = &found {
            assert!(p.stoppable && p.name.to_lowercase().starts_with("python"), "{p:?}");
            // The same pid with another start is another process.
            assert!(!stop(&PortProcess { started: p.started + 1, ..p.clone() }));
            assert!(holder(port).is_some());
            // A zombie on Unix until it is waited for.
            let waiter = std::thread::spawn(move || child.wait());
            assert!(stop(p));
            assert!(waiter.join().unwrap().is_ok());
            assert_eq!(holder(port), None);
            assert!(!stop(p));
        } else {
            let _ = child.kill();
            let _ = child.wait();
            // Where the system does not tell.
            assert_eq!((found, cfg!(any(windows, target_os = "linux"))), (Some(Holder::Unknown), false));
        }
    }
}
