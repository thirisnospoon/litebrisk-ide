//! The power supplies of `/sys/class/power_supply`, read when the kernel says that one of
//! them changed (its uevents, on a netlink socket every user may read).

#[cfg(any(target_os = "linux", test))]
use std::path::Path;

#[cfg(target_os = "linux")]
const SUPPLIES: &str = "/sys/class/power_supply";

/// Whether the supplies in `dir` say that a battery feeds the computer; None without them.
#[cfg(any(target_os = "linux", test))]
fn on_battery(dir: &Path) -> Option<bool> {
    let mut discharging = None;
    for d in std::fs::read_dir(dir).ok()?.flatten() {
        let read = |name: &str| std::fs::read_to_string(d.path().join(name)).unwrap_or_default().trim().to_string();
        // A mouse or a headset has a battery too.
        if read("scope") == "Device" {
            continue;
        }
        match read("type").as_str() {
            "Battery" => discharging = Some(discharging.unwrap_or(false) || read("status") == "Discharging"),
            "" => {}
            _ if read("online") == "1" => return Some(false),
            _ => {}
        }
    }
    discharging
}

#[cfg(target_os = "linux")]
pub fn watch() {
    let thread = std::thread::Builder::new().name("power".into());
    let _ = thread.spawn(|| {
        let mut last = None;
        let mut look = || {
            let now = on_battery(Path::new(SUPPLIES));
            if now != last {
                last = now;
                if let Some(now) = now {
                    super::tell(now);
                }
            }
            now.is_some()
        };
        // A computer without a battery has nothing to wait for.
        if !look() {
            return;
        }
        let Some(events) = Uevents::open() else { return };
        while let Some(message) = events.next() {
            if message.split(|b| *b == 0).any(|f| f == b"SUBSYSTEM=power_supply") {
                look();
            }
        }
    });
}

#[cfg(not(target_os = "linux"))]
pub fn watch() {}

/// The kernel's messages about devices.
#[cfg(target_os = "linux")]
struct Uevents(std::os::fd::OwnedFd);

#[cfg(target_os = "linux")]
impl Uevents {
    fn open() -> Option<Uevents> {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        // SAFETY: plain calls; the descriptor is owned as soon as it is known to be one, and
        // the address is a zeroed `sockaddr_nl` with its size.
        unsafe {
            let fd = libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::NETLINK_KOBJECT_UEVENT);
            if fd < 0 {
                return None;
            }
            let fd = OwnedFd::from_raw_fd(fd);
            let mut to: libc::sockaddr_nl = std::mem::zeroed();
            to.nl_family = libc::AF_NETLINK as libc::sa_family_t;
            // The kernel's own messages.
            to.nl_groups = 1;
            let bound = libc::bind(fd.as_raw_fd(), std::ptr::addr_of!(to).cast(), std::mem::size_of_val(&to) as libc::socklen_t);
            (bound == 0).then_some(Uevents(fd))
        }
    }

    /// Waits for the next message; None when there will be none.
    fn next(&self) -> Option<Vec<u8>> {
        use std::os::fd::AsRawFd;
        let mut buf = vec![0u8; 8192];
        loop {
            // SAFETY: the buffer is as long as the call is told.
            let n = unsafe { libc::recv(self.0.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n > 0 {
                buf.truncate(n as usize);
                return Some(buf);
            }
            match std::io::Error::last_os_error().raw_os_error() {
                // More came at once than fits: what was lost may have been about the power.
                Some(libc::ENOBUFS) => return Some(b"SUBSYSTEM=power_supply".to_vec()),
                Some(libc::EINTR) => {}
                _ => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_supplies_tell() {
        let dir = std::env::temp_dir().join(format!("litebrisk-power-{}", std::process::id()));
        let put = |supply: &str, files: &[(&str, &str)]| {
            let _ = std::fs::create_dir_all(dir.join(supply));
            for (name, text) in files {
                std::fs::write(dir.join(supply).join(name), format!("{text}\n")).unwrap();
            }
        };
        assert_eq!(super::on_battery(&dir), None);
        put("mouse", &[("type", "Battery"), ("scope", "Device"), ("status", "Discharging")]);
        assert_eq!(super::on_battery(&dir), None);
        put("BAT0", &[("type", "Battery"), ("status", "Discharging")]);
        assert_eq!(super::on_battery(&dir), Some(true));
        put("AC", &[("type", "Mains"), ("online", "1")]);
        assert_eq!(super::on_battery(&dir), Some(false));
        put("AC", &[("online", "0")]);
        put("BAT0", &[("status", "Full")]);
        assert_eq!(super::on_battery(&dir), Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
