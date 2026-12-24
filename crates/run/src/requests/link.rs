//! The connections from the servers' hooks: one listener on the loopback address for a window,
//! and a [`Watch`] with a token of its own for each run. The threads wait in reads, so an idle
//! server costs nothing.

use super::Seen;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The header with the ticket of a request that is sent as a user.
pub const SIGN_IN_HEADER: &str = "X-Litebrisk-Sign-In";
/// A request with a body of 64 KB and hundreds of queries stays below this.
const MAX_LINE: u64 = 4 << 20;
/// Processes of one run that may be connected: workers.
const MAX_LINKS: usize = 64;
const HELLO: Duration = Duration::from_secs(5);
/// A server stopped by a debugger does not answer.
const ANSWER: Duration = Duration::from_secs(3);

pub enum Event {
    /// A process of the server has a web framework in it.
    Connected,
    Request(Box<Seen>),
    /// One of its processes ended.
    Gone,
}

/// A user of the site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: String,
    pub name: String,
    pub superuser: bool,
    pub staff: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Users {
    List(Vec<User>),
    /// The framework can only be told an id (Flask-Login has no list of users).
    ById,
}

/// Why a request cannot be sent as a user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No server of this run, or none that listens there.
    NotRunning,
    /// Its debug mode is off.
    Debug,
    /// Neither Django's `auth` nor Flask-Login is in it.
    NoAuth,
    /// FastAPI and Starlette leave to each project who the user is.
    Framework,
    /// Stopped by a debugger, or busy.
    NoAnswer,
    Error(String),
}

impl Refusal {
    pub fn text(&self) -> String {
        match self {
            Refusal::NotRunning => i18n::tr("the server is not running, or it was not started from this window").into(),
            Refusal::Debug => i18n::tr("the server is not in its debug mode (DEBUG = True in Django, --debug in Flask)").into(),
            Refusal::NoAuth => i18n::tr("the site has neither Django's own users nor Flask-Login").into(),
            Refusal::Framework => i18n::tr("FastAPI has no users of its own: each project checks them in its own way").into(),
            Refusal::NoAnswer => i18n::tr("the server does not answer (is it stopped by the debugger?)").into(),
            Refusal::Error(e) => e.clone(),
        }
    }
}

struct Link {
    id: u64,
    pid: u32,
    kind: String,
    stream: TcpStream,
}

struct Run {
    /// What the hook waits for before it says anything: another program that got the port
    /// does not know it.
    proof: String,
    on: Box<dyn Fn(Event) + Send + Sync>,
    links: Mutex<Vec<Link>>,
    asked: Mutex<HashMap<u64, Sender<Value>>>,
}

#[derive(Default)]
struct Shared {
    runs: Mutex<HashMap<String, Arc<Run>>>,
    closed: AtomicBool,
    ids: AtomicU64,
}

/// A thread that panicked with the lock left nothing half done here.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Listener {
    port: u16,
    shared: Arc<Shared>,
}

impl Listener {
    pub fn start() -> std::io::Result<Listener> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared::default());
        let of = shared.clone();
        std::thread::Builder::new().name("requests".into()).spawn(move || {
            for stream in listener.incoming() {
                if of.closed.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(stream) = stream else {
                    // Out of handles: not a reason to spin.
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let of = of.clone();
                let _ = std::thread::Builder::new().name("requests-link".into()).spawn(move || serve(&of, stream));
            }
        })?;
        Ok(Listener { port, shared })
    }

    /// A run about to start; `on` is called from the threads of its connections.
    pub fn watch(&self, on: impl Fn(Event) + Send + Sync + 'static) -> std::io::Result<Watch> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let (token, proof) = (hex(&bytes[..16]), hex(&bytes[16..]));
        let run = Arc::new(Run { proof, on: Box::new(on), links: Default::default(), asked: Default::default() });
        lock(&self.shared.runs).insert(token.clone(), run.clone());
        Ok(Watch { port: self.port, token, run, shared: self.shared.clone() })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
        // Wakes the thread that waits for connections.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
    }
}

fn read_line(from: &mut BufReader<TcpStream>, line: &mut Vec<u8>) -> bool {
    line.clear();
    matches!(from.by_ref().take(MAX_LINE).read_until(b'\n', line), Ok(n) if n > 0) && line.ends_with(b"\n")
}

/// The first line of a connection. It has to come soon; what follows may take hours.
fn hello(reader: &mut BufReader<TcpStream>) -> Option<Value> {
    // Windows keeps the timeout with the handle: the one that reads is the one to change.
    reader.get_ref().set_read_timeout(Some(HELLO)).ok()?;
    let mut line = Vec::new();
    let said = read_line(reader, &mut line).then(|| serde_json::from_slice(&line).ok()).flatten();
    reader.get_ref().set_read_timeout(None).ok()?;
    said
}

fn serve(shared: &Shared, stream: TcpStream) {
    let (Ok(reading), Ok(waking)) = (stream.try_clone(), stream.try_clone()) else { return };
    let mut reader = BufReader::new(reading);
    let Some(hello) = hello(&mut reader) else { return };
    let run = hello["token"].as_str().and_then(|t| lock(&shared.runs).get(t).cloned());
    let (Some(run), Some(pid)) = (run, hello["pid"].as_u64().and_then(|p| u32::try_from(p).ok())) else { return };
    if (&stream).write_all(format!("{}\n", run.proof).as_bytes()).is_err() {
        return;
    }
    let id = shared.ids.fetch_add(1, Ordering::Relaxed) + 1;
    {
        let mut links = lock(&run.links);
        if links.len() >= MAX_LINKS {
            return;
        }
        links.push(Link { id, pid, kind: hello["kind"].as_str().unwrap_or_default().into(), stream });
    }
    (run.on)(Event::Connected);
    let mut line = Vec::new();
    while read_line(&mut reader, &mut line) {
        let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
        if let Some(kind) = v["kind"].as_str() {
            if let Some(l) = lock(&run.links).iter_mut().find(|l| l.id == id) {
                l.kind = kind.into();
            }
        } else if let Some(answered) = v["reply"].as_u64() {
            let to = lock(&run.asked).get(&answered).cloned();
            if let Some(to) = to {
                let _ = to.send(v);
            }
        } else if let Ok(seen) = serde_json::from_value::<Seen>(v) {
            (run.on)(Event::Request(Box::new(seen)));
        }
    }
    let _ = waking.shutdown(Shutdown::Both);
    lock(&run.links).retain(|l| l.id != id);
    (run.on)(Event::Gone);
}

/// One run of a server. Dropping it ends its connections.
pub struct Watch {
    port: u16,
    token: String,
    run: Arc<Run>,
    shared: Arc<Shared>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        lock(&self.shared.runs).remove(&self.token);
        for l in lock(&self.run.links).iter() {
            let _ = l.stream.shutdown(Shutdown::Both);
        }
    }
}

impl Watch {
    /// What the hook is told in the environment.
    pub(super) fn address(&self) -> String {
        format!("{}:{}:{}", self.port, self.token, self.run.proof)
    }

    /// Some process of the server is there.
    pub fn is_live(&self) -> bool {
        !lock(&self.run.links).is_empty()
    }

    /// Does this server listen on `port` of this computer? The socket may be held by the
    /// process that started the workers. Lists processes: call it in the background.
    pub fn listens_on(&self, port: u16) -> bool {
        let Some(platform::port::Holder::Process(holder)) = platform::port::holder(port) else { return false };
        let pids: Vec<u32> = lock(&self.run.links).iter().map(|l| l.pid).collect();
        if pids.contains(&holder.pid) {
            return true;
        }
        let parents: HashMap<u32, u32> = platform::process::processes().iter().map(|p| (p.pid, p.parent)).collect();
        // A worker is a child of the holder, or of its launcher (a venv's python.exe).
        let above = |pid: u32| std::iter::successors(Some(pid), |p| parents.get(p).copied()).take(5);
        pids.iter().any(|p| above(*p).any(|a| a == holder.pid))
    }

    /// The answers of the server's processes, those that came in time.
    fn ask(&self, mut what: Value) -> Result<Vec<Value>, Refusal> {
        let id = self.shared.ids.fetch_add(1, Ordering::Relaxed) + 1;
        what["id"] = json!(id);
        let line = format!("{what}\n");
        let (tx, rx) = channel();
        lock(&self.run.asked).insert(id, tx);
        let mut asked = 0;
        for l in lock(&self.run.links).iter() {
            asked += usize::from((&l.stream).write_all(line.as_bytes()).is_ok());
        }
        let until = Instant::now() + ANSWER;
        let mut answers = Vec::new();
        while answers.len() < asked {
            match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(v) => answers.push(v),
                Err(_) => break,
            }
        }
        lock(&self.run.asked).remove(&id);
        match (asked, answers.is_empty()) {
            (0, _) => Err(Refusal::NotRunning),
            (_, true) => Err(Refusal::NoAnswer),
            _ => Ok(answers),
        }
    }

    /// The users whose name has `like` in it, at most a hundred. Waits for the server.
    pub fn users(&self, like: &str) -> Result<Users, Refusal> {
        let answers = self.ask(json!({ "do": "users", "like": like }))?;
        for a in &answers {
            if a["by_id"] == true {
                return Ok(Users::ById);
            }
            if let Some(list) = a["users"].as_array() {
                let user = |u: &Value| Some(User { id: u[0].as_str()?.into(), name: u[1].as_str()?.into(), superuser: u[2] == true, staff: u[3] == true });
                return Ok(Users::List(list.iter().filter_map(user).collect()));
            }
        }
        Err(why_not(&answers))
    }

    /// The ticket for a request to `url` as user `id`; `None` when it goes to another server.
    /// Waits for the server.
    pub fn sign_in(&self, id: &str, method: &str, url: &str) -> Option<Result<String, Refusal>> {
        crate::tunnel::Site::of(url)?;
        let url = http_client::client::Url::parse(url).ok()?;
        self.listens_on(url.port).then(|| self.ticket(id, method, &url.target))
    }

    /// The value of [`SIGN_IN_HEADER`] for one request as user `id`: good once, for this
    /// method and address, within a minute, from this computer. Waits for the server.
    pub fn ticket(&self, id: &str, method: &str, target: &str) -> Result<String, Refusal> {
        let answers = self.ask(json!({ "do": "ticket", "user": id, "method": method, "path": target }))?;
        // One of each process: any of them may be the one that gets the request.
        let tickets: Vec<&str> = answers.iter().filter_map(|a| a["ticket"].as_str()).collect();
        if tickets.is_empty() {
            return Err(why_not(&answers));
        }
        Ok(tickets.join(","))
    }
}

fn why_not(answers: &[Value]) -> Refusal {
    let why = |w: &str| answers.iter().any(|a| a["why"] == w);
    if why("debug") {
        Refusal::Debug
    } else if why("auth") {
        Refusal::NoAuth
    } else if why("framework") {
        Refusal::Framework
    } else {
        Refusal::Error(answers.iter().find_map(|a| a["error"].as_str()).unwrap_or_default().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_server_stays_connected() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut server = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut reader = BufReader::new(listener.accept().unwrap().0);
        server.write_all(b"{\"token\":\"t\"}\n").unwrap();
        assert_eq!(hello(&mut reader).unwrap()["token"], "t");
        assert_eq!(reader.get_ref().read_timeout().unwrap(), None);
    }
}
