//! The address a run's web server prints when it starts, for "Open in Browser".

use crate::{Command, RunConfig, RunKind};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    /// As this machine's browser opens it.
    pub url: String,
}

/// Words of a line that says where a server listens, in lower case. A link in other output
/// (a log of requests, a message about a proxy) is not an offer to open it.
const ANNOUNCES: &[&str] = &[
    "running on", "running at", "listening on", "listening at", "listening:", "serving on", "serving at", "serving http on", "started at", "started on", "available at", "ready on",
    "ready at", "server at", "local:", "local url", "local address", "open your browser", "view it in your browser", "is running",
];

/// The server announced last in `output`, the end of what the run `cfg` printed.
pub fn find(output: &str, cfg: &RunConfig, cmd: &Command) -> Option<Server> {
    let lines: Vec<&str> = output.lines().collect();
    lines.iter().rev().find_map(|line| {
        let lower = line.to_lowercase();
        let url = crate::find_urls(line).into_iter().find_map(|(_, url)| Some((local(&url)?, url)));
        let ((url, port), printed) = match url {
            Some(found) => found,
            None => {
                let port = port_only(&lower, cfg.kind)?;
                ((format!("http://localhost:{port}"), port), String::new())
            }
        };
        // Some print the address on a line of its own.
        let alone = line.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '*' | '•' | '>' | '➜')) == printed;
        let announced = printed.is_empty() || alone || ANNOUNCES.iter().any(|w| lower.contains(w));
        (announced && crate::ssh::forwards(cmd, port)).then_some(Server { url })
    })
}

/// `url` for the browser and its port, when it is an address of this machine. A server on all
/// interfaces (`0.0.0.0`, `[::]`) is reached through `localhost`.
fn local(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']')?;
            (host, after.strip_prefix(':'))
        }
        None => authority.split_once(':').map_or((authority, None), |(h, p)| (h, Some(p))),
    };
    let shown = port.map(|p| format!(":{p}")).unwrap_or_default();
    let port = match port {
        Some(p) => p.parse().ok().filter(|p| *p > 0)?,
        None if scheme == "https" => 443,
        None => 80,
    };
    let host = match host {
        "0.0.0.0" | "::" | "::1" => "localhost",
        "localhost" | "127.0.0.1" => host,
        h if h.ends_with(".localhost") => host,
        _ => return None,
    };
    Some((format!("{scheme}://{host}{shown}{path}"), port))
}

/// Node servers often print only the port: "Server listening on port 3000".
fn port_only(lower: &str, kind: RunKind) -> Option<u16> {
    if !matches!(kind, RunKind::Node | RunKind::Npm) || !["listening on", "running on", "started on"].iter().any(|w| lower.contains(w)) {
        return None;
    }
    // A database or a socket server says the same: it must call itself a server or an app.
    if !["server", "app", "express", "http"].iter().any(|w| lower.contains(w)) {
        return None;
    }
    let rest = lower.split_once("port")?.1.trim_start_matches(':').trim_start();
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    rest[..digits].parse().ok().filter(|p| *p > 0)
}

/// Whether the run `cfg` serves a FastAPI application with its documentation at the usual `/docs`.
pub fn has_docs(cfg: &RunConfig, root: &Path, cmd: &Command, read: &dyn Fn(&Path) -> Option<String>) -> bool {
    // `app/main.py`, or `app.main:app` as uvicorn takes it.
    let target = cfg.target.split(':').next().unwrap_or_default();
    let source = if target.ends_with(".py") { read(&root.join(target)) } else { read(&cmd.cwd.join(target.replace('.', "/")).with_extension("py")) };
    match source {
        Some(text) => (cfg.kind == RunKind::FastApi || text.contains("FastAPI(")) && !["docs_url", "openapi_url", "root_path"].iter().any(|w| text.contains(w)),
        None => cfg.kind == RunKind::FastApi,
    }
}

/// The address of the API documentation of the server at `url`.
pub fn api_docs(url: &str) -> String {
    let rest = url.find("://").map_or(0, |i| i + 3);
    let end = url[rest..].find(['/', '?', '#']).map_or(url.len(), |i| rest + i);
    format!("{}/docs", &url[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn cmd(args: &[&str]) -> Command {
        Command { program: PathBuf::from("python"), args: args.iter().map(|a| a.to_string()).collect(), cwd: PathBuf::new(), env: Default::default() }
    }

    fn found(kind: RunKind, output: &str) -> Option<String> {
        find(output, &RunConfig { kind, ..Default::default() }, &cmd(&[])).map(|s| s.url)
    }

    #[test]
    fn what_servers_print() {
        for (output, url) in [
            ("INFO:     Uvicorn running on http://127.0.0.1:8000 (Press CTRL+C to quit)", "http://127.0.0.1:8000"),
            ("Starting development server at http://127.0.0.1:8000/\nQuit the server with CTRL-BREAK.", "http://127.0.0.1:8000/"),
            (" * Running on all addresses (0.0.0.0)\n * Running on http://127.0.0.1:5000\n * Running on http://192.168.1.5:5000\nPress CTRL+C to quit", "http://127.0.0.1:5000"),
            ("  You can now view your Streamlit app in your browser.\n\n  Local URL: http://localhost:8501\n  Network URL: http://192.168.1.5:8501\n", "http://localhost:8501"),
            ("  VITE v5.0.0  ready in 300 ms\n\n  ➜  Local:   http://localhost:5173/\n  ➜  Network: use --host to expose\n", "http://localhost:5173/"),
            ("   - Local:        http://localhost:3000", "http://localhost:3000"),
            ("Serving HTTP on :: port 8000 (http://[::]:8000/) ...", "http://localhost:8000/"),
            ("INFO:     Uvicorn running on http://0.0.0.0:80", "http://localhost:80"),
            ("Running on local URL:  https://[::1]:7860/a?b=c", "https://localhost:7860/a?b=c"),
            ("Jupyter is ready:\n    http://localhost:8888/lab?token=abc", "http://localhost:8888/lab?token=abc"),
            ("Running on http://localhost", "http://localhost"),
        ] {
            assert_eq!(found(RunKind::Python, output).as_deref(), Some(url), "{output}");
        }
    }

    #[test]
    fn what_is_no_server() {
        for output in [
            "",
            "GET http://localhost:8000/users 200",
            "Cannot connect to http://localhost:9200",
            "Running on http://192.168.1.5:8000",
            "Running on http://example.com:8000",
            "Running on http://localhost.example.com:8000",
            "Running on http://localhost:99999",
            "Running on http://localhost:0",
            "Server listening on port 3000",
        ] {
            assert_eq!(found(RunKind::Python, output), None, "{output}");
        }
    }

    #[test]
    fn the_last_server_wins_and_node_names_ports() {
        assert_eq!(found(RunKind::Python, "Running on http://localhost:5000\nport taken\nRunning on http://localhost:5001").as_deref(), Some("http://localhost:5001"));
        assert_eq!(found(RunKind::Node, "Server listening on port 3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(found(RunKind::Npm, "App running on port: 4000!").as_deref(), Some("http://localhost:4000"));
        assert_eq!(found(RunKind::Node, "Redis listening on port 6379"), None);
    }

    #[test]
    fn only_forwarded_ports_of_a_remote_run() {
        let mut remote = cmd(&["-q", "-L", "8000:127.0.0.1:8000", "host", "script"]);
        remote.env.insert(crate::ssh::HOST_ENV.into(), "user@host".into());
        let find = |out: &str| find(out, &RunConfig::default(), &remote).map(|s| s.url);
        assert_eq!(find("Running on http://0.0.0.0:8000").as_deref(), Some("http://localhost:8000"));
        assert_eq!(find("Running on http://0.0.0.0:8001"), None);
    }

    #[test]
    fn documentation() {
        let docs = |kind: RunKind, target: &str, source: Option<&str>| {
            let cfg = RunConfig { kind, target: target.into(), ..Default::default() };
            let read = |p: &Path| source.filter(|_| p.ends_with("api/main.py")).map(str::to_string);
            has_docs(&cfg, Path::new("/p"), &Command { cwd: "/p".into(), ..cmd(&[]) }, &read)
        };
        let app = Some("app = FastAPI()");
        assert!(docs(RunKind::Python, "api/main.py", app) && docs(RunKind::FastApi, "api.main:app", app) && docs(RunKind::FastApi, "other:app", None));
        assert!(!docs(RunKind::Python, "api/main.py", Some("app = Flask()")) && !docs(RunKind::Python, "x.py", None));
        assert!(!docs(RunKind::FastApi, "api.main:app", Some("app = FastAPI(docs_url=None)")));
        assert_eq!(api_docs("http://localhost:8000/"), "http://localhost:8000/docs");
        assert_eq!(api_docs("http://localhost:8000"), "http://localhost:8000/docs");
        assert_eq!(api_docs("http://localhost:8000/x?y"), "http://localhost:8000/docs");
    }
}
