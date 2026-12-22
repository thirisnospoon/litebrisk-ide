use super::{Holder, PortProcess};
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER};
use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, IsProcessCritical, OpenProcess, OpenProcessToken, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE,
};

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;

pub fn holder(port: u16) -> Option<Holder> {
    // The port sits in network order in the low half of its field.
    let is_port = |field: u32| u16::from_be(field as u16) == port;
    let v4 = listeners::<MIB_TCPROW_OWNER_PID>(AF_INET).into_iter().filter(|r| is_port(r.dwLocalPort)).map(|r| r.dwOwningPid);
    let v6 = listeners::<MIB_TCP6ROW_OWNER_PID>(AF_INET6).into_iter().filter(|r| is_port(r.dwLocalPort)).map(|r| r.dwOwningPid);
    let pids: Vec<u32> = v4.chain(v6).collect();
    if pids.is_empty() {
        return None;
    }
    let all = crate::process::processes();
    // A socket may outlive the process that opened it, in a child that inherited it.
    let found = pids.iter().find_map(|pid| all.iter().find(|p| p.pid == *pid));
    Some(found.map_or(Holder::Unknown, |p| {
        let started = stoppable(p.pid).filter(|_| !super::forwards(&p.name));
        Holder::Process(PortProcess { pid: p.pid, name: p.name.clone(), stoppable: started.is_some(), started: started.unwrap_or(0) })
    }))
}

/// The rows of the table of listening sockets. `Row` must be the row type of `family`.
fn listeners<Row: Copy>(family: u32) -> Vec<Row> {
    let mut size = 0u32;
    // SAFETY: a null table with size 0 only asks for the size.
    unsafe { GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0) };
    // The table may grow between the calls.
    for _ in 0..4 {
        size += 1024;
        // u32: the alignment of the count and of the rows after it.
        let mut buf = vec![0u32; size as usize / 4 + 1];
        size = (buf.len() * 4) as u32;
        // SAFETY: `buf` is `size` bytes long.
        let err = unsafe { GetExtendedTcpTable(buf.as_mut_ptr() as *mut c_void, &mut size, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        if err == 0 {
            let room = (buf.len() - 1) * 4 / std::mem::size_of::<Row>();
            let n = (buf[0] as usize).min(room);
            // SAFETY: `n` rows, made of u32 and bytes only, follow the count and fit into `buf`.
            return unsafe { std::slice::from_raw_parts(buf[1..].as_ptr() as *const Row, n) }.to_vec();
        }
    }
    Vec::new()
}

/// A process handle, closed when dropped. While it is open the pid is not given to another
/// process.
struct Process(HANDLE);

impl Process {
    fn open(pid: u32) -> Option<Self> {
        // SAFETY: plain call; a null handle means no such process or no right to end it.
        let h = unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
        (!h.is_null()).then_some(Self(h))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: opened by `open` and closed only here.
        unsafe { CloseHandle(self.0) };
    }
}

/// When `pid` started, if the user may stop it: a process of theirs, and not one that
/// Windows cannot do without.
fn stoppable(pid: u32) -> Option<u64> {
    if pid <= 4 || pid == std::process::id() {
        return None;
    }
    let p = Process::open(pid)?;
    let mut critical = 0;
    // SAFETY: the handle is open for the calls.
    let ours = unsafe { IsProcessCritical(p.0, &mut critical) != 0 && critical == 0 && same_user(p.0) };
    if !ours {
        return None;
    }
    crate::process::started(pid)
}

/// The `TOKEN_USER` of a process, in a buffer aligned for it.
fn user(process: HANDLE) -> Option<Vec<u64>> {
    // SAFETY: the token is closed before returning; `buf` is as long as the call is told.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        // The structure and the longest SID (68 bytes) after it.
        let mut buf = vec![0u64; 16];
        let mut len = 0;
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr() as *mut c_void, (buf.len() * 8) as u32, &mut len);
        CloseHandle(token);
        (ok != 0).then_some(buf)
    }
}

fn same_user(process: HANDLE) -> bool {
    // SAFETY: both buffers hold a TOKEN_USER whose SID lies in the same buffer.
    unsafe {
        let (Some(a), Some(b)) = (user(process), user(GetCurrentProcess())) else { return false };
        let sid = |buf: &Vec<u64>| (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid;
        EqualSid(sid(&a), sid(&b)) != 0
    }
}

pub fn stop(p: &PortProcess) -> bool {
    // Open until it has ended: the pid stays its own.
    let Some(open) = Process::open(p.pid) else { return false };
    // SAFETY: the handle is open for the calls.
    let ended = |ms| unsafe { WaitForSingleObject(open.0, ms) == WAIT_OBJECT_0 };
    // A process that has ended can still be opened while anybody holds a handle to it.
    if ended(0) || stoppable(p.pid) != Some(p.started) {
        return false;
    }
    crate::process::kill_pid_tree(p.pid);
    ended(5000)
}
