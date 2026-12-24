//! The requests a FastAPI, Django or Flask server started here answered: what ran before the
//! handler, the SQL of each line, why the input was refused. A small hook in the server
//! (`requests/boot.py`, `requests/watch.py`; only server configurations get it, [`attach`])
//! tells them over a connection to this computer's loopback address ([`Listener`]).
//!
//! What it sends has real headers and bodies, so that a request can be sent again: they stay
//! in memory, and whoever shows them masks the secrets.

mod link;
pub mod place;
mod problems;
pub mod shown;

pub use link::{Event, Listener, Refusal, User, Users, Watch, SIGN_IN_HEADER};
pub use problems::sentence;

use crate::{Command, RunConfig, RunKind};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};

const BOOT: &str = include_str!("requests/boot.py");
const WATCH: &str = include_str!("requests/watch.py");
const VAR: &str = "LITEBRISK_IDE_REQUESTS";
const ROOT_VAR: &str = "LITEBRISK_IDE_REQUESTS_ROOT";

/// The same statement this many times from one line in one request is an N+1 pattern.
pub const N_PLUS_ONE: usize = 5;
/// Requests of one server that are remembered, and the memory they may take together.
const MAX_KEPT: usize = 500;
const MAX_BYTES: usize = 16 << 20;

/// A function or a class of the program as Python names it; `line` is 1-based, 0 when Python
/// does not know it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Place {
    pub name: String,
    pub file: String,
    #[serde(default)]
    pub line: usize,
    /// The field of the class, or the parameter of the function, that is meant.
    #[serde(default)]
    pub field: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Middleware,
    Dependency,
    /// Flask's functions before each request.
    BeforeRequest,
}

/// Something that ran before the handler.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Step {
    pub kind: StepKind,
    #[serde(flatten)]
    pub place: Place,
    pub ms: f64,
    /// A dependency of a dependency.
    #[serde(default)]
    pub depth: usize,
    /// It answered itself or raised: the request went no further.
    #[serde(default)]
    pub answered: bool,
}

/// One statement a line sent, `count` times.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(from = "(String, usize, String, usize, f64)")]
pub struct Sql {
    /// Empty when no code of the project was on the way.
    pub file: String,
    /// 1-based.
    pub line: usize,
    pub text: String,
    pub count: usize,
    pub ms: f64,
}

impl From<(String, usize, String, usize, f64)> for Sql {
    fn from((file, line, text, count, ms): (String, usize, String, usize, f64)) -> Self {
        Sql { file, line, text, count, ms }
    }
}

impl Sql {
    pub fn is_n_plus_one(&self) -> bool {
        self.count >= N_PLUS_ONE
    }
}

/// A piece of the way to a refused value: `items`, 0, `price`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Key {
    Index(usize),
    Name(String),
}

/// A value the framework refused.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Problem {
    /// `body`, `query`, `path`, `header`, `cookie`, `form`.
    #[serde(rename = "in", default)]
    pub part: String,
    #[serde(default)]
    pub field: Vec<Key>,
    /// The framework's code: `int_parsing`, `required`.
    #[serde(rename = "type", default)]
    pub code: String,
    #[serde(rename = "msg", default)]
    pub message: String,
    #[serde(default)]
    pub got: Option<String>,
    #[serde(rename = "ctx", default)]
    pub limits: HashMap<String, String>,
    #[serde(default)]
    pub model: Option<Place>,
}

impl Problem {
    /// `items[0].price`; empty for a problem of the whole.
    pub fn path(&self) -> String {
        let mut out = String::new();
        for k in &self.field {
            match k {
                Key::Index(i) => out.push_str(&format!("[{i}]")),
                Key::Name(n) if out.is_empty() => out.push_str(n),
                Key::Name(n) => out.push_str(&format!(".{n}")),
            }
        }
        out
    }
}

/// A request and what the server did with it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Seen {
    /// When it came, in milliseconds since the epoch.
    pub at: u64,
    pub pid: u32,
    pub ms: f64,
    pub method: String,
    /// With its query, as it was sent.
    pub path: String,
    pub scheme: String,
    /// The address the server listens on.
    #[serde(default)]
    server: Vec<serde_json::Value>,
    pub headers: Vec<(String, String)>,
    #[serde(deserialize_with = "from_hex")]
    pub body: Vec<u8>,
    /// The body is all there: the program read it to its end, and it is not too long to keep.
    pub whole: bool,
    pub status: Option<u16>,
    /// The class of an exception the framework did not turn into an answer.
    pub error: Option<String>,
    pub handler: Option<Place>,
    pub route: Option<String>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub sql: Vec<Sql>,
    /// Statements beyond those listed.
    #[serde(default)]
    pub sql_left: usize,
    #[serde(default)]
    pub problems: Vec<Problem>,
    /// Sent by the IDE as this user; `signed_in` once the program asked who it is.
    pub user: Option<String>,
    #[serde(default)]
    pub signed_in: bool,
    /// Why that user was not taken: `debug`, `user`.
    pub refused: Option<String>,
    /// Requests before this one that were too many to be told.
    #[serde(default)]
    pub dropped: usize,
}

fn from_hex<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let s = String::deserialize(d)?;
    let digit = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    s.as_bytes().chunks(2).map(|c| Some(digit(c[0])? << 4 | digit(*c.get(1)?)?)).collect::<Option<_>>().ok_or_else(|| serde::de::Error::custom("not hexadecimal"))
}

impl Seen {
    pub fn queries(&self) -> usize {
        self.sql.iter().map(|s| s.count).sum::<usize>() + self.sql_left
    }

    pub fn sql_ms(&self) -> f64 {
        self.sql.iter().map(|s| s.ms).sum()
    }

    /// Does sending it again change data?
    pub fn changes_data(&self) -> bool {
        !matches!(self.method.as_str(), "GET" | "HEAD" | "OPTIONS")
    }

    pub fn port(&self) -> Option<u16> {
        self.server.get(1)?.as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0)
    }

    /// Its address on this computer, whatever name the server was called by.
    pub fn url(&self) -> Option<String> {
        let host = match self.server.first().and_then(|h| h.as_str()) {
            Some(h) if h.contains(':') => "[::1]",
            _ => "127.0.0.1",
        };
        Some(format!("{}://{host}:{}{}", if self.scheme == "https" { "https" } else { "http" }, self.port()?, self.path))
    }

    /// The headers to send it again with: those about the old connection are made anew.
    pub fn headers_again(&self) -> Vec<(String, String)> {
        const OWN: &[&str] = &["connection", "content-length", "transfer-encoding", "keep-alive", "upgrade", "te", "trailer", "expect", "accept-encoding"];
        self.headers.iter().filter(|(k, _)| !OWN.iter().any(|o| k.eq_ignore_ascii_case(o))).cloned().collect()
    }

    /// The memory it takes, about.
    fn size(&self) -> usize {
        let headers: usize = self.headers.iter().map(|(k, v)| k.len() + v.len() + 48).sum();
        let sql: usize = self.sql.iter().map(|s| s.text.len() + s.file.len() + 96).sum();
        let steps = self.steps.len() * 300;
        1000 + self.path.len() + self.body.len() + headers + sql + steps + self.problems.len() * 1000
    }

    /// The queries of each line of the project: by file, then by the 0-based line.
    pub fn sql_by_line(&self) -> HashMap<PathBuf, BTreeMap<usize, LineSql>> {
        let mut out: HashMap<PathBuf, BTreeMap<usize, LineSql>> = HashMap::new();
        for s in self.sql.iter().filter(|s| !s.file.is_empty() && s.line > 0) {
            let l = out.entry(PathBuf::from(&s.file)).or_default().entry(s.line - 1).or_default();
            l.queries += s.count;
            l.ms += s.ms;
            l.same = l.same.max(s.count);
        }
        out
    }
}

/// What a line sent to the database in one request.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineSql {
    pub queries: usize,
    pub ms: f64,
    /// The statement sent most often: how many times.
    pub same: usize,
}

impl LineSql {
    pub fn is_n_plus_one(&self) -> bool {
        self.same >= N_PLUS_ONE
    }
}

/// The last requests of a server, the oldest first.
#[derive(Default)]
pub struct Log {
    kept: VecDeque<(u64, Seen)>,
    bytes: usize,
    last_id: u64,
    /// What each line sent when it was last run in a request, and in which.
    lines: HashMap<PathBuf, BTreeMap<usize, (LineSql, u64)>>,
}

impl Log {
    /// Its number, by which it is found while it is remembered.
    pub fn add(&mut self, seen: Seen) -> u64 {
        self.last_id += 1;
        let id = self.last_id;
        for (file, lines) in seen.sql_by_line() {
            self.lines.entry(file).or_default().extend(lines.into_iter().map(|(l, sql)| (l, (sql, id))));
        }
        self.bytes += seen.size();
        self.kept.push_back((id, seen));
        while self.kept.len() > MAX_KEPT || (self.bytes > MAX_BYTES && self.kept.len() > 1) {
            if let Some((old, s)) = self.kept.pop_front() {
                self.bytes -= s.size();
                for lines in self.lines.values_mut() {
                    lines.retain(|_, (_, id)| *id != old);
                }
                self.lines.retain(|_, l| !l.is_empty());
            }
        }
        id
    }

    pub fn len(&self) -> usize {
        self.kept.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    /// By its place in the list.
    pub fn at(&self, i: usize) -> Option<(u64, &Seen)> {
        self.kept.get(i).map(|(id, s)| (*id, s))
    }

    /// The place of a request in the list.
    pub fn position(&self, id: u64) -> Option<usize> {
        let first = self.kept.front()?.0;
        usize::try_from(id.checked_sub(first)?).ok().filter(|i| *i < self.kept.len())
    }

    pub fn get(&self, id: u64) -> Option<&Seen> {
        self.at(self.position(id)?).map(|(_, s)| s)
    }

    pub fn clear(&mut self) {
        (self.kept, self.bytes) = Default::default();
        self.lines.clear();
    }

    /// The queries of the lines (0-based) of each file, with the request they are from.
    pub fn sql_files(&self) -> impl Iterator<Item = (&Path, &BTreeMap<usize, (LineSql, u64)>)> {
        self.lines.iter().map(|(f, l)| (f.as_path(), l))
    }
}

/// Servers of other packages, as `python -m` names them.
const SERVER_MODULES: &[&str] = &["uvicorn", "flask", "fastapi", "gunicorn", "hypercorn", "daphne", "granian", "waitress"];
/// Calls that start one from a script.
const SERVER_CALLS: &[&str] = &["uvicorn.run(", "app.run(", "application.run(", "hypercorn.run", "waitress.serve(", "serve(app", "make_server("];

/// Does the configuration start a web server? A script is asked with `read`.
pub fn is_server(cfg: &RunConfig, root: &Path, read: &dyn Fn(&Path) -> Option<String>) -> bool {
    match cfg.kind {
        RunKind::FastApi | RunKind::Flask | RunKind::Django => true,
        RunKind::Python if cfg.module => {
            let module = cfg.target.trim().split('.').next().unwrap_or_default();
            SERVER_MODULES.contains(&module)
        }
        RunKind::Python => {
            let script = crate::resolve(root, &cfg.target);
            if script.file_name().is_some_and(|n| n == "manage.py") {
                return crate::split_args(&cfg.parameters).iter().any(|a| a.starts_with("runserver"));
            }
            read(&script).is_some_and(|text| SERVER_CALLS.iter().any(|c| text.contains(c)))
        }
        _ => false,
    }
}

/// The configuration for a run that a debugger is to stop in: a reloader answers the requests
/// in a second process, which the debugger does not see.
pub fn without_reloader(cfg: &RunConfig) -> RunConfig {
    let mut cfg = cfg.clone();
    let words = crate::split_args(&cfg.parameters);
    let django = cfg.kind == RunKind::Django || words.iter().any(|w| w == "runserver");
    let flask = cfg.kind == RunKind::Flask || (cfg.module && cfg.target.trim() == "flask");
    let mut kept: Vec<String> = Vec::new();
    let mut words = words.into_iter();
    while let Some(w) = words.next() {
        match w.as_str() {
            "--reload" => {}
            // With a value of its own.
            "--workers" | "--reload-dir" | "--reload-include" | "--reload-exclude" | "--reload-delay" => drop(words.next()),
            w if ["--workers=", "--reload-"].iter().any(|p| w.starts_with(p)) => {}
            _ => kept.push(w),
        }
    }
    let off = if django { Some("--noreload") } else { flask.then_some("--no-reload") };
    if let Some(off) = off.filter(|o| !kept.iter().any(|k| k == o)) {
        kept.push(off.into());
    }
    let quoted = kept.iter().map(|k| if k.is_empty() || k.contains([' ', '\t']) { format!("\"{k}\"") } else { k.replace('"', "\\\"") });
    cfg.parameters = quoted.collect::<Vec<_>>().join(" ");
    cfg
}

/// Puts the hook on the path of the server `cmd` starts and of its workers. It reports to
/// `watch`.
pub fn attach(cmd: &mut Command, root: &Path, watch: &Watch) -> std::io::Result<()> {
    // As `stacks`: what is in here runs in the user's programs, so not a shared folder.
    let folder = platform::dirs::config_dir().join("requests").join("hook");
    for (name, text) in [("sitecustomize.py", BOOT), ("watch.py", WATCH)] {
        let file = folder.join(name);
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text) {
            std::fs::create_dir_all(&folder)?;
            platform::fs::write_atomic(&file, text.as_bytes())?;
        }
    }
    let sep = platform::shell::path_separator();
    let hook = folder.display().to_string();
    let own = cmd.env.get("PYTHONPATH").cloned().or_else(|| std::env::var("PYTHONPATH").ok()).unwrap_or_default();
    // Once, also when the command of an earlier run is started again.
    let rest = own.split(sep).filter(|p| !p.is_empty() && *p != hook);
    let path = std::iter::once(hook.as_str()).chain(rest).collect::<Vec<_>>().join(sep);
    cmd.env.insert("PYTHONPATH".into(), path);
    cmd.env.insert(VAR.into(), watch.address());
    cmd.env.insert(ROOT_VAR.into(), root.display().to_string());
    Ok(())
}

/// A run without the hook, when the command of an earlier run had it.
pub fn detach(cmd: &mut Command) {
    cmd.env.remove(VAR);
}

#[cfg(test)]
#[path = "requests/tests.rs"]
mod tests;
