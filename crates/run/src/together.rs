//! Everything a project runs, started by one Compound: what each program waits for, the log
//! they share, the Docker Compose service as a configuration, and the Compound a project
//! could have (its databases, its server, Celery, the frontend).

use crate::devcontainer::{compose_services, is_compose_file, project_name};
use crate::{resolve, split_args, Command, RunConfig, RunKind};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};

/// When a program counts as ready and the ones after it may start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wait {
    /// A server accepts connections on this port of this computer.
    Port(u16),
    /// It ended with exit code 0 (migrations, a build).
    Exit,
    /// Docker calls the container healthy.
    Healthy,
    /// It printed this.
    Prints(String),
}

impl Wait {
    fn parse(s: &str) -> Option<Wait> {
        let s = s.trim();
        if let Some(p) = s.parse().ok().filter(|p| *p > 0) {
            return Some(Wait::Port(p));
        }
        let (word, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
        let rest = rest.trim();
        match word.to_ascii_lowercase().as_str() {
            "port" => rest.parse().ok().filter(|p| *p > 0).map(Wait::Port),
            "exit" if rest.is_empty() => Some(Wait::Exit),
            "healthy" if rest.is_empty() => Some(Wait::Healthy),
            "prints" if !rest.is_empty() => Some(Wait::Prints(rest.to_string())),
            _ => None,
        }
    }
}

impl std::fmt::Display for Wait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Wait::Port(p) => write!(f, "port {p}"),
            Wait::Exit => f.write_str("exit"),
            Wait::Healthy => f.write_str("healthy"),
            Wait::Prints(t) => write!(f, "prints {t}"),
        }
    }
}

/// `db: port 5432; migrate: exit` by the names of the configurations. The error is the part
/// that cannot be read. A name may hold a colon, so the last one that leaves a condition counts.
pub fn waits(text: &str) -> Result<BTreeMap<String, Wait>, String> {
    let mut out = BTreeMap::new();
    for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let found = part.match_indices(':').find_map(|(i, _)| Some((part[..i].trim(), Wait::parse(&part[i + 1..])?)));
        match found.filter(|(name, _)| !name.is_empty()) {
            Some((name, wait)) => out.insert(name.to_string(), wait),
            None => return Err(part.to_string()),
        };
    }
    Ok(out)
}

/// The programs that start at once, and what the last of them is waited for before the next.
#[derive(Clone, Debug, PartialEq)]
pub struct Stage {
    pub members: Vec<RunConfig>,
    pub wait: Option<(String, Wait)>,
}

pub fn stages(members: Vec<RunConfig>, waits: &BTreeMap<String, Wait>) -> Vec<Stage> {
    let mut out = Vec::new();
    let mut now = Vec::new();
    let n = members.len();
    for (i, m) in members.into_iter().enumerate() {
        let wait = waits.get(&m.name).map(|w| (m.name.clone(), w.clone()));
        now.push(m);
        if wait.is_some() || i + 1 == n {
            out.push(Stage { members: std::mem::take(&mut now), wait });
        }
    }
    out
}

/// A server listens on `port` of this computer. Blocks for up to half a second.
pub fn port_open(port: u16) -> bool {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
    let limit = std::time::Duration::from_millis(250);
    [IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)].into_iter().any(|ip| TcpStream::connect_timeout(&SocketAddr::new(ip, port), limit).is_ok())
}

// --- Docker Compose --------------------------------------------------------------------

fn compose_args(root: &Path, cfg: &RunConfig, rest: &[&str]) -> Command {
    let file = resolve(root, cfg.target.trim());
    let mut args: Vec<String> = ["compose", "-f"].map(str::to_string).to_vec();
    // The same project name as the ▶ of the file's services: the same containers.
    args.extend([file.display().to_string(), "-p".into(), project_name(root)]);
    args.extend(rest.iter().map(|s| s.to_string()));
    let cwd = file.parent().map(Path::to_path_buf).unwrap_or_else(|| root.to_path_buf());
    Command { program: crate::ssh::docker_exe(), args, cwd, env: Default::default() }
}

/// `docker compose up` of the configuration's services (all of them when it names none), in
/// the foreground: its output is the services' log.
pub fn compose_up(root: &Path, cfg: &RunConfig) -> Result<Command, String> {
    let file = resolve(root, cfg.target.trim());
    if cfg.target.trim().is_empty() || !file.is_file() {
        return Err(format!("'{}': there is no Compose file {}", cfg.name, file.display()));
    }
    let mut c = compose_args(root, cfg, &["up"]);
    c.args.extend(split_args(&cfg.script));
    Ok(c)
}

/// Stops the containers of a configuration: ending `docker compose up` leaves them running
/// when it is killed.
pub fn compose_stop(root: &Path, cfg: &RunConfig) -> Command {
    let mut c = compose_args(root, cfg, &["stop"]);
    c.args.extend(split_args(&cfg.script));
    c
}

/// Prints the state of the configuration's containers for [`health`].
pub fn compose_state(root: &Path, cfg: &RunConfig) -> Command {
    let mut c = compose_args(root, cfg, &["ps", "--all", "--format", "json"]);
    c.args.extend(split_args(&cfg.script));
    c
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// Not made yet, or its checks have not passed yet.
    Starting,
    Healthy,
    /// Running, and the image has no health check: there is nothing more to wait for.
    NoCheck,
    Unhealthy,
}

/// The worst state in what `docker compose ps --format json` printed: an array, or an object
/// a line in newer versions.
pub fn health(output: &str) -> Health {
    let all: Vec<Value> = match serde_json::from_str::<Value>(output) {
        Ok(Value::Array(a)) => a,
        Ok(v) => vec![v],
        Err(_) => output.lines().filter_map(|l| serde_json::from_str(l).ok()).collect(),
    };
    let of = |v: &Value| {
        let field = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
        match (field("Health").as_str(), field("State").as_str()) {
            ("healthy", _) => Health::Healthy,
            ("unhealthy", _) => Health::Unhealthy,
            ("", "running") => Health::NoCheck,
            _ => Health::Starting,
        }
    };
    let all: Vec<Health> = all.iter().map(of).collect();
    [Health::Unhealthy, Health::Starting, Health::NoCheck].into_iter().find(|h| all.contains(h)).unwrap_or(if all.is_empty() { Health::Starting } else { Health::Healthy })
}

// --- The common log --------------------------------------------------------------------

/// Lines and bytes kept to show again when the filter changes.
const KEPT_LINES: usize = 20_000;
const KEPT_BYTES: usize = 8 << 20;
/// A line longer than this is shown in parts: a program may never end one.
const LONGEST: usize = 8 << 10;
/// The widest name before the lines.
const NAME: usize = 16;

/// The terminal colours of the programs, by their place: indexes of the theme's palette. Red
/// is for errors.
pub const COLORS: [u8; 8] = [6, 3, 5, 2, 4, 14, 11, 13];

struct Program {
    name: String,
    shown: bool,
    /// Unfinished lines of stdout and stderr.
    open: [Vec<u8>; 2],
}

struct Entry {
    program: usize,
    error: bool,
    /// Said by the IDE, not by the program.
    note: bool,
    text: String,
}

/// The output of several programs in one, line by line. What its methods return is written to
/// a console.
#[derive(Default)]
pub struct Board {
    programs: Vec<Program>,
    lines: VecDeque<Entry>,
    bytes: usize,
}

impl Board {
    pub fn new(names: &[String]) -> Self {
        Board { programs: names.iter().map(|n| Program { name: n.clone(), shown: true, open: Default::default() }).collect(), ..Default::default() }
    }

    fn show(&self, e: &Entry) -> String {
        let p = &self.programs[e.program];
        if !p.shown {
            return String::new();
        }
        let width = self.programs.iter().map(|p| p.name.chars().count()).max().unwrap_or(0).min(NAME);
        let mut name: String = p.name.chars().take(width).collect();
        if p.name.chars().count() > width {
            name.pop();
            name.push('…');
        }
        let color = COLORS[e.program % COLORS.len()];
        let color = if color < 8 { 30 + color } else { 82 + color };
        let red = if e.error { "\x1b[31m" } else { "" };
        format!("\x1b[{color}m{name:width$} │\x1b[0m {red}{}\x1b[0m\r\n", e.text)
    }

    fn push(&mut self, program: usize, error: bool, line: &[u8]) -> String {
        self.add(Entry { program, error, note: false, text: clean(&String::from_utf8_lossy(line)) })
    }

    fn add(&mut self, e: Entry) -> String {
        let out = self.show(&e);
        self.bytes += e.text.len();
        self.lines.push_back(e);
        while self.lines.len() > KEPT_LINES || self.bytes > KEPT_BYTES {
            self.bytes -= self.lines.pop_front().map_or(0, |e| e.text.len());
        }
        out
    }

    /// Output of a program: the lines it finished.
    pub fn feed(&mut self, program: usize, error: bool, bytes: &[u8]) -> String {
        let Some(p) = self.programs.get_mut(program) else { return String::new() };
        let mut open = std::mem::take(&mut p.open[usize::from(error)]);
        open.extend_from_slice(bytes);
        let mut out = String::new();
        let mut from = 0;
        while let Some(n) = open[from..].iter().position(|b| *b == b'\n') {
            out.push_str(&self.push(program, error, &open[from..from + n]));
            from += n + 1;
        }
        open.drain(..from);
        if open.len() > LONGEST {
            out.push_str(&self.push(program, error, &open));
            open.clear();
        }
        self.programs[program].open[usize::from(error)] = open;
        out
    }

    /// The program ended: what it did not finish.
    pub fn flush(&mut self, program: usize) -> String {
        let Some(p) = self.programs.get_mut(program) else { return String::new() };
        let open = std::mem::take(&mut p.open);
        open.iter().enumerate().filter(|(_, b)| !b.is_empty()).map(|(i, b)| self.push(program, i == 1, b)).collect()
    }

    /// A line of the IDE about a program.
    pub fn note(&mut self, program: usize, text: &str) -> String {
        if program >= self.programs.len() {
            return String::new();
        }
        self.add(Entry { program, error: false, note: true, text: format!("\x1b[2m{text}") })
    }

    pub fn is_shown(&self, program: usize) -> bool {
        self.programs.get(program).is_some_and(|p| p.shown)
    }

    /// Shows or hides a program, or with `only` shows it alone (all when it is alone already).
    pub fn filter(&mut self, program: usize, only: bool) {
        if !only {
            if let Some(p) = self.programs.get_mut(program) {
                p.shown = !p.shown;
            }
            return;
        }
        let alone = self.programs.iter().enumerate().all(|(i, p)| p.shown == (i == program));
        for (i, p) in self.programs.iter_mut().enumerate() {
            p.shown = alone || i == program;
        }
    }

    /// Everything kept of the programs shown.
    pub fn all(&self) -> String {
        self.lines.iter().map(|e| self.show(e)).collect()
    }

    /// Clear All: nothing comes back when the filter changes.
    pub fn clear(&mut self) {
        self.lines.clear();
        self.bytes = 0;
    }

    /// `text` is in what the program printed and the log still has.
    pub fn printed(&self, program: usize, text: &str) -> bool {
        self.lines.iter().any(|e| e.program == program && !e.note && e.text.contains(text))
    }
}

/// A line as it ends up on a screen: of a progress bar only its last state, of the escape
/// sequences only the colours (one that moves the cursor would write over other programs).
fn clean(line: &str) -> String {
    let line = line.trim_end_matches('\r');
    let line = line.rsplit('\r').next().unwrap_or(line);
    let mut out = String::with_capacity(line.len());
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            if c == '\t' || !c.is_control() {
                out.push(c);
            }
            continue;
        }
        match it.next() {
            Some('[') => {
                let mut seq = String::new();
                for c in it.by_ref() {
                    seq.push(c);
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
                if seq.ends_with('m') {
                    out.push_str("\x1b[");
                    out.push_str(&seq);
                }
            }
            // An operating system command, up to its terminator.
            Some(']') => {
                while let Some(c) = it.next() {
                    if c == '\x07' || c == '\x1b' && it.next_if_eq(&'\\').is_some() {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

// --- What a project has -----------------------------------------------------------------

/// A service of a Compose file that comes from an image: a database, a broker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Service {
    name: String,
    port: Option<u16>,
    checked: bool,
}

fn services(text: &str) -> Vec<Service> {
    let names = compose_services(text);
    let mut out: Vec<(Service, bool, bool)> = Vec::new();
    let mut inside = false;
    let mut level = None;
    let mut ports = false;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            inside = t.starts_with("services:");
            continue;
        }
        if !inside {
            continue;
        }
        if indent == *level.get_or_insert(indent) {
            let key = t.split(':').next().unwrap_or_default().trim_matches(['"', '\'']);
            if names.iter().any(|n| n == key) {
                out.push((Service { name: key.to_string(), ..Default::default() }, false, false));
            }
            ports = false;
            continue;
        }
        let Some((s, image, built)) = out.last_mut() else { continue };
        let item = t.strip_prefix('-').map(|v| v.trim().trim_matches(['"', '\'']));
        match (t.split(':').next().unwrap_or_default(), item) {
            ("published", _) if ports => s.port = s.port.or_else(|| t.split_once(':')?.1.trim().trim_matches(['"', '\'']).parse().ok()),
            (_, Some(v)) if ports => {
                // `127.0.0.1:5433:5432/tcp`: the port of this computer is the last but one.
                let mut parts = v.rsplit(':');
                parts.next();
                s.port = s.port.or_else(|| parts.next()?.parse().ok());
            }
            (key, None) => {
                ports = key == "ports";
                *image |= key == "image";
                *built |= key == "build";
                s.checked |= key == "healthcheck";
            }
            _ => {}
        }
    }
    out.into_iter().filter(|(_, image, built)| *image && !*built).map(|(s, _, _)| s).collect()
}

/// `app = Celery(...)` at the top level of a module.
fn celery_app(src: &str) -> bool {
    src.lines().any(|l| !l.starts_with([' ', '\t', '#']) && l.split_once('=').is_some_and(|(v, r)| v.trim().chars().all(|c| c.is_alphanumeric() || c == '_') && r.trim_start().trim_start_matches("celery.").starts_with("Celery(")))
}

/// Configurations for what the project runs, and the Compound that starts them all; `None`
/// when there are fewer than two programs. `files` are the project's files. Reads files.
pub fn suggest(root: &Path, files: &[PathBuf], existing: &[RunConfig]) -> Option<Vec<RunConfig>> {
    /// Larger files are not where an application is made.
    const LARGEST: u64 = 512 << 10;
    let read = |p: &Path| std::fs::metadata(p).ok().filter(|m| m.len() <= LARGEST).and_then(|_| std::fs::read_to_string(p).ok());
    let depth = |p: &Path| p.strip_prefix(root).map_or(usize::MAX, |r| r.components().count());
    let mut near: Vec<&PathBuf> = files.iter().filter(|p| depth(p) <= 4).collect();
    near.sort_by_key(|p| (depth(p), p.as_path()));
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();

    let mut found: Vec<(RunConfig, Option<Wait>)> = Vec::new();
    if let Some(file) = near.iter().find(|p| depth(p) <= 2 && is_compose_file(&name(p))) {
        for s in services(&read(file).unwrap_or_default()) {
            let wait = if s.checked { Some(Wait::Healthy) } else { s.port.map(Wait::Port) };
            found.push((RunConfig { name: s.name.clone(), kind: RunKind::Compose, target: crate::relativize(root, file), script: s.name, ..Default::default() }, wait));
        }
    }
    let server = match crate::django::find_manage(root) {
        Some((manage, _)) => Some(RunConfig::for_django(root, RunKind::Django, &manage, false)),
        None => crate::web::find_app(root, None).map(|(kind, file, target)| RunConfig { temporary: false, ..RunConfig::for_web(kind, &file, target) }),
    };
    found.extend(server.map(|c| (c, None)));
    let celery = near.iter().filter(|p| p.extension().is_some_and(|e| e == "py")).find(|p| read(p).is_some_and(|s| celery_app(&s)));
    if let Some(module) = celery.and_then(|p| crate::web::module_of(root, p)) {
        // Celery's default pool forks, which Windows cannot.
        let pool = if cfg!(windows) { " --pool=solo" } else { "" };
        found.push((RunConfig { name: "Celery".into(), module: true, target: "celery".into(), parameters: format!("-A {module} worker -l info{pool}"), ..Default::default() }, None));
    }
    let package = near.iter().filter(|p| name(p) == "package.json").find_map(|p| {
        let scripts = crate::node::scripts(&read(p)?);
        let script = ["dev", "start", "serve"].into_iter().find(|n| scripts.iter().any(|s| s.name == *n))?;
        let mut c = RunConfig { temporary: false, ..RunConfig::for_npm(root, p, script) };
        c.name = format!("frontend ({script})");
        Some(c)
    });
    found.extend(package.map(|c| (c, None)));
    if found.len() < 2 {
        return None;
    }

    // A configuration the project has already is used as it is.
    let same = |c: &RunConfig| existing.iter().find(|e| e.kind == c.kind && e.module == c.module && e.target == c.target && e.script == c.script && (!c.module || e.parameters == c.parameters));
    let mut taken: Vec<String> = existing.iter().map(|c| c.name.clone()).collect();
    let mut unique = |base: &str| {
        let name = std::iter::once(base.to_string()).chain((2..).map(|i| format!("{base} ({i})"))).find(|n| !taken.contains(n)).unwrap_or_default();
        taken.push(name.clone());
        name
    };
    let (mut out, mut names, mut waits) = (Vec::new(), Vec::new(), Vec::new());
    for (mut c, wait) in found {
        match same(&c) {
            Some(e) => c.name = e.name.clone(),
            None => {
                // `;` stands between names.
                c.name = unique(&c.name.replace(';', " "));
                out.push(c.clone());
            }
        }
        waits.extend(wait.map(|w| format!("{}: {w}", c.name)));
        names.push(c.name);
    }
    let all = RunConfig { name: unique("Everything"), kind: RunKind::Compound, target: names.join(";"), wait_for: waits.join("; "), ..Default::default() };
    out.push(all);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_waited_for() {
        let w = waits("db: port 5432; migrate: exit;; web (a:b): prints Uvicorn running on http://x:80 ; cache: Healthy").unwrap();
        assert_eq!(w["db"], Wait::Port(5432));
        assert_eq!((&w["migrate"], &w["cache"]), (&Wait::Exit, &Wait::Healthy));
        assert_eq!(w["web (a:b)"], Wait::Prints("Uvicorn running on http://x:80".into()));
        assert_eq!(waits("server: 8000").unwrap()["server"], Wait::Port(8000));
        assert_eq!(waits(" ; ").unwrap().len(), 0);
        for bad in ["db", "db: port", "db: port 0", "db: 0", "db: port 99999", ": exit", "db: exit 1", "db: prints"] {
            assert_eq!(waits(bad), Err(bad.to_string()), "{bad}");
        }
        for w in [Wait::Port(1), Wait::Exit, Wait::Healthy, Wait::Prints("a b".into())] {
            assert_eq!(Wait::parse(&w.to_string()), Some(w));
        }
    }

    #[test]
    fn programs_start_in_stages() {
        let c = |n: &str| RunConfig { name: n.into(), ..Default::default() };
        let w = waits("db: port 1; gone: exit; last: exit").unwrap();
        let s = stages(vec![c("db"), c("a"), c("b"), c("last")], &w);
        let shown: Vec<(Vec<&str>, bool)> = s.iter().map(|s| (s.members.iter().map(|m| m.name.as_str()).collect(), s.wait.is_some())).collect();
        assert_eq!(shown, [(vec!["db"], true), (vec!["a", "b", "last"], true)]);
        assert_eq!(stages(vec![c("a"), c("b")], &BTreeMap::new()).len(), 1);
        assert!(stages(Vec::new(), &w).is_empty());
    }

    #[test]
    fn a_port_that_listens() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(port_open(port));
        drop(l);
        assert!(!port_open(port));
    }

    #[test]
    fn states_of_containers() {
        assert_eq!(health(""), Health::Starting);
        assert_eq!(health("[]"), Health::Starting);
        assert_eq!(health("{\"State\":\"running\",\"Health\":\"healthy\"}\n{\"State\":\"running\",\"Health\":\"starting\"}\n"), Health::Starting);
        assert_eq!(health("{\"State\":\"running\",\"Health\":\"healthy\"}\n"), Health::Healthy);
        assert_eq!(health("[{\"State\":\"running\",\"Health\":\"\"},{\"State\":\"running\",\"Health\":\"healthy\"}]"), Health::NoCheck);
        assert_eq!(health("{\"State\":\"running\",\"Health\":\"unhealthy\"}"), Health::Unhealthy);
        assert_eq!(health("{\"State\":\"exited\",\"Health\":\"\"}"), Health::Starting);
        assert_eq!(health("no such service"), Health::Starting);
    }

    fn plain(s: &str) -> String {
        clean_all(s)
    }

    /// Without colours, lines kept.
    fn clean_all(s: &str) -> String {
        let mut out = String::new();
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c == '\x1b' {
                it.by_ref().find(|c| *c == 'm');
            } else if c != '\r' {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn one_log_of_several_programs() {
        let mut b = Board::new(&["db".into(), "server".into()]);
        assert_eq!(b.feed(0, false, b"half"), "");
        assert_eq!(plain(&b.feed(1, true, "готово\r\nx".as_bytes())), "server │ готово\n");
        assert_eq!(plain(&b.feed(0, false, b" line\nnext\n")), "db     │ half line\ndb     │ next\n");
        assert_eq!(plain(&b.flush(1)), "server │ x\n");
        b.filter(0, false);
        assert_eq!((b.is_shown(0), b.feed(0, false, b"hidden\n").as_str()), (false, ""));
        assert_eq!(plain(&b.all()), "server │ готово\nserver │ x\n");
        b.filter(0, true);
        assert_eq!(plain(&b.all()), "db     │ half line\ndb     │ next\ndb     │ hidden\n");
        b.filter(0, true);
        assert_eq!(b.all().lines().count(), 5);
        b.note(1, "waiting for ready");
        assert!(!b.printed(1, "ready"), "what the IDE says is not what the program printed");
        assert!(b.printed(0, "hidden") && !b.printed(1, "hidden"));
        b.clear();
        assert_eq!(b.all(), "");
        assert_eq!(b.feed(7, false, b"x\n") + &b.flush(7) + &b.note(7, "x"), "");
    }

    #[test]
    fn lines_as_a_screen_shows_them() {
        assert_eq!(clean("10%\r50%\r100%\r"), "100%");
        assert_eq!(clean("\x1b[2K\x1b[1A\x1b[32mok\x1b[0m\x07"), "\x1b[32mok\x1b[0m");
        assert_eq!(clean("\x1b]0;title\x07a\x1b]8;;u\x1b\\b\x1b"), "ab");
        assert_eq!(clean("\x1b[31"), "");
    }

    #[test]
    fn the_log_is_bounded() {
        let mut b = Board::new(&["a".into()]);
        assert_eq!(b.feed(0, false, &vec![b'x'; LONGEST + 1]).matches('│').count(), 1);
        for _ in 0..3 {
            b.feed(0, false, "y\n".repeat(KEPT_LINES).as_bytes());
        }
        assert_eq!(b.lines.len(), KEPT_LINES);
        b.feed(0, false, format!("{}\n", "z".repeat(100_000)).repeat(100).as_bytes());
        assert!(b.bytes <= KEPT_BYTES, "{}", b.bytes);
    }

    const COMPOSE: &str = "version: '3'\nservices:\n  db:\n    image: postgres:16\n    ports:\n      - \"127.0.0.1:5433:5432\"\n    healthcheck:\n      test: pg_isready\n  redis:\n    image: redis\n    ports:\n      - 6379:6379\n  mail:\n    image: mailhog\n    ports:\n      - target: 25\n        published: 1025\n  web:\n    build: .\n    image: mine\n    ports: ['8000:8000']\nvolumes:\n  data:\n";

    #[test]
    fn services_from_images() {
        let s = |n: &str, port, checked| Service { name: n.into(), port, checked };
        assert_eq!(services(COMPOSE), [s("db", Some(5433), true), s("redis", Some(6379), false), s("mail", Some(1025), false)]);
        assert!(services("services:\n").is_empty() && services("").is_empty());
    }

    #[test]
    fn a_compound_of_what_the_project_has() {
        let root = std::env::temp_dir().join(format!("litebrisk-together é {}", std::process::id()));
        let w = |p: &str, t: &str| {
            let p = root.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, t).unwrap();
            p
        };
        let files = vec![
            w("compose.yaml", COMPOSE),
            w("app/main.py", "from fastapi import FastAPI\napp = FastAPI()\n"),
            w("app/tasks.py", "from celery import Celery\nworker = Celery('x')\n"),
            w("frontend/package.json", "{\"scripts\": {\"build\": \"x\", \"dev\": \"vite\"}}"),
        ];
        let mine = RunConfig { name: "my server".into(), kind: RunKind::FastApi, target: "app.main:app".into(), ..Default::default() };
        let taken = RunConfig { name: "redis".into(), ..Default::default() };
        let all = suggest(&root, &files, &[mine, taken]).unwrap();
        let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["db", "redis (2)", "mail", "Celery", "frontend (dev)", "Everything"]);
        let every = all.last().unwrap();
        assert_eq!(every.target, "db;redis (2);mail;my server;Celery;frontend (dev)");
        assert_eq!(every.wait_for, "db: healthy; redis (2): port 6379; mail: port 1025");
        assert_eq!(waits(&every.wait_for).unwrap().len(), 3);
        assert!(all[3].parameters.starts_with("-A app.tasks worker"));
        assert_eq!((all[1].script.as_str(), all[4].script.as_str()), ("redis", "dev"));

        let up = compose_up(&root, &all[0]).unwrap();
        assert_eq!((up.args.last().unwrap().as_str(), up.args.contains(&"up".to_string())), ("db", true));
        assert_eq!(compose_stop(&root, &all[0]).args[5..], ["stop", "db"]);
        assert!(compose_up(&root, &RunConfig { target: "no.yaml".into(), ..Default::default() }).is_err());
        std::fs::remove_file(root.join("compose.yaml")).unwrap();
        assert!(suggest(&root, &files[1..2], &[]).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
