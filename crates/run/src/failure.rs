//! Why a run failed, read from the end of its output, for the failures the IDE can help with:
//! a module that is not installed and a port that is taken.

use crate::{Command, RunConfig};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// `ModuleNotFoundError: No module named 'x'`, or `python -m x` without x.
    MissingModule(String),
    PortInUse(u16),
}

/// How many of the last lines of the output [`find`] needs.
pub const TAIL: usize = 200;

/// The error a script ends with is in its last lines; one further up was handled, or led to
/// another error that is shown after it.
const LAST: usize = 5;
/// A server prints a traceback or advice after "address already in use".
const PORT_LAST: usize = 40;

/// Why the run `cfg`, started as `cmd`, failed. `output` is the end of what it printed.
pub fn find(output: &str, cfg: &RunConfig, cmd: &Command) -> Option<Failure> {
    let lines: Vec<&str> = output.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    if let Some(at) = lines.iter().rposition(|l| says_port_in_use(l)).filter(|at| lines.len() - at <= PORT_LAST) {
        return port(&lines, at, cfg, cmd).map(Failure::PortInUse);
    }
    let last = if cfg.kind.is_tests() { lines.len() } else { LAST };
    lines.iter().rev().take(last).find_map(|l| missing_module(l)).map(Failure::MissingModule)
}

fn missing_module(line: &str) -> Option<String> {
    // pytest marks the lines of an error with `E`.
    let line = line.trim_start();
    let line = line.strip_prefix("E ").unwrap_or(line).trim_start();
    let at = line.find("No module named ")?;
    let before = line[..at].trim_end().strip_suffix(':')?;
    // `ModuleNotFoundError: No module named 'x'`, or `C:\...\python.exe: No module named x`.
    let program = before.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    if before != "ModuleNotFoundError" && !program.starts_with("python") {
        return None;
    }
    let rest = line[at + "No module named ".len()..].trim_start_matches('\'');
    let (name, after) = rest.split_at(rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.'))).unwrap_or(rest.len()));
    // "…; 'x' is not a package": x is there, and it is another module than the program expects.
    (!name.is_empty() && !after.trim_start_matches('\'').starts_with(';')).then(|| name.to_string())
}

/// Whether the project itself has the top-level module of `module`: then its folder is not
/// on `sys.path`, and no package would help. `files` are relative to the project, with `/`.
pub fn in_project(files: &[String], module: &str) -> bool {
    let top = module.split('.').next().unwrap_or(module);
    let (file, init, dir) = (format!("{top}.py"), format!("{top}/__init__.py"), format!("{top}/"));
    let ends = |f: &str, tail: &str| f.strip_suffix(tail).is_some_and(|rest| rest.is_empty() || rest.ends_with('/'));
    files.iter().any(|f| {
        ends(f, &file) || ends(f, &init)
            // A package without `__init__.py`.
            || (f.ends_with(".py") && f.strip_prefix("src/").unwrap_or(f).starts_with(&dir))
    })
}

fn says_port_in_use(line: &str) -> bool {
    // EADDRINUSE is 98 on Linux, 48 on macOS and 10048 on Windows, where the text after it is
    // in the system's language.
    ["[WinError 10048]", "[Errno 10048]", "[Errno 98]", "[Errno 48]", "EADDRINUSE", "port is already in use"].iter().any(|s| line.contains(s))
        || (line.starts_with("Port ") || line.contains(" Port ")) && (line.contains("is in use") || line.contains("is already in use"))
}

/// The port the run could not take: as the message names it, else as the run was told it,
/// else from the source lines of the traceback. `at`: the line with the message.
fn port(lines: &[&str], at: usize, cfg: &RunConfig, cmd: &Command) -> Option<u16> {
    let line = lines[at];
    port_word(line, "Port ")
        .or_else(|| address_port(line))
        // Node prints the error's fields: `port: 3000`.
        .or_else(|| lines[at..].iter().find_map(|l| port_word(l.trim_start(), "port: ")))
        .or_else(|| lines[at..].iter().find_map(|l| port_word(l, "Port ")))
        .or_else(|| crate::ssh::server_port(cfg.kind, &cmd.args))
        .or_else(|| argument_port(&cmd.args))
        .or_else(|| lines[..at].iter().rev().take(PORT_LAST).find_map(|l| source_port(l)))
}

fn number(s: &str) -> Option<u16> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    s[..digits].parse().ok().filter(|&p| p > 0)
}

fn port_word(line: &str, word: &str) -> Option<u16> {
    number(&line[line.find(word)? + word.len()..])
}

/// `('127.0.0.1', 8000)`, `127.0.0.1:8000`, `:::3000`.
fn address_port(line: &str) -> Option<u16> {
    tuple_port(line).or_else(|| {
        let host_and_port = line.split_whitespace().last()?;
        let (_, port) = host_and_port.rsplit_once(':')?;
        port.bytes().all(|b| b.is_ascii_digit()).then(|| number(port)).flatten()
    })
}

/// The number after the host: `("", 8000)`, `('::1', 8000, 0, 0)`.
fn tuple_port(line: &str) -> Option<u16> {
    line.match_indices(", ").find_map(|(i, _)| {
        let rest = &line[i + 2..];
        let port = number(rest)?;
        let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        (after.starts_with(')') || after.starts_with(", 0")).then_some(port)
    })
}

/// `--port 8000`, `--port=8000`, `-p 8000`, `-m http.server [8000]`.
fn argument_port(args: &[String]) -> Option<u16> {
    let whole = |s: &String| s.parse::<u16>().ok().filter(|&p| p > 0);
    let after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
    after("--port")
        .or_else(|| after("-p"))
        .and_then(whole)
        .or_else(|| args.iter().find_map(|a| a.strip_prefix("--port=")).and_then(number))
        .or_else(|| {
            let i = args.iter().position(|a| a == "http.server")?;
            Some(args[i + 1..].iter().find_map(whole).unwrap_or(8000))
        })
}

/// A source line of the traceback that opens the port: `server.bind(("", 8000))`,
/// `app.run(port=8000)`.
fn source_port(line: &str) -> Option<u16> {
    let lower = line.to_ascii_lowercase();
    if !["bind(", "server(", "listen(", "serve(", "port"].iter().any(|w| lower.contains(w)) {
        return None;
    }
    port_word(&lower.replace(' ', ""), "port=").or_else(|| tuple_port(line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunKind;
    use std::path::PathBuf;

    fn run(kind: RunKind, args: &[&str], output: &str) -> Option<Failure> {
        let cmd = Command { program: PathBuf::from("python"), args: args.iter().map(|a| a.to_string()).collect(), cwd: PathBuf::new(), env: Default::default() };
        find(output, &RunConfig { kind, ..Default::default() }, &cmd)
    }

    fn script(output: &str) -> Option<Failure> {
        run(RunKind::Python, &["app.py"], output)
    }

    fn module(name: &str) -> Option<Failure> {
        Some(Failure::MissingModule(name.into()))
    }

    const TRACE: &str = "Traceback (most recent call last):\n  File \"C:\\p\\app.py\", line 1, in <module>\n    import yaml\n";

    #[test]
    fn missing_modules() {
        assert_eq!(script(&format!("{TRACE}ModuleNotFoundError: No module named 'yaml'\n\n")), module("yaml"));
        assert_eq!(script("ModuleNotFoundError: No module named 'google.cloud'"), module("google.cloud"));
        assert_eq!(script("C:\\p\\.venv\\Scripts\\python.exe: No module named uvicorn"), module("uvicorn"));
        assert_eq!(script("/usr/bin/python3: No module named flask"), module("flask"));
        // The module is there; it is not what the program takes it for.
        assert_eq!(script("ModuleNotFoundError: No module named 'app.db'; 'app' is not a package"), None);
        assert_eq!(script("python: No module named app.__main__; 'app' is a package and cannot be directly executed"), None);
        // Only talked about.
        assert_eq!(script("INFO: No module named 'yaml', using json"), None);
        assert_eq!(script(""), None);
    }

    #[test]
    fn an_error_followed_by_another_is_not_the_reason() {
        let chained = format!(
            "{TRACE}ModuleNotFoundError: No module named 'yaml'\n\nDuring handling of the above exception, another exception occurred:\n\n{}",
            "Traceback (most recent call last):\n  File \"app.py\", line 4, in <module>\n    raise RuntimeError(1)\nRuntimeError: 1\n"
        );
        assert_eq!(script(&chained), None);
    }

    #[test]
    fn missing_modules_of_tests() {
        let out = format!("E   ModuleNotFoundError: No module named 'numpy'\n{}", "=== short test summary info ===\nERROR test_a.py\n".repeat(5));
        assert_eq!(run(RunKind::Pytest, &[], &out), module("numpy"));
    }

    #[test]
    fn project_modules() {
        let files: Vec<String> = ["app/main.py", "src/shop/cart.py", "tools/lib/helpers.py", "pkg/util/__init__.py", "docs/yaml.md"].map(String::from).into();
        for m in ["app", "shop", "shop.cart", "helpers", "util.x"] {
            assert!(in_project(&files, m), "{m}");
        }
        for m in ["yaml", "help", "cart2", "docs"] {
            assert!(!in_project(&files, m), "{m}");
        }
    }

    #[test]
    fn ports_in_messages() {
        let port = |p| Some(Failure::PortInUse(p));
        let uvicorn = "INFO:     Started server process [4]\nERROR:    [Errno 10048] error while attempting to bind on address ('127.0.0.1', 8001): only one usage of each socket address\nINFO:     Waiting for application shutdown.\n";
        assert_eq!(run(RunKind::FastApi, &["-m", "uvicorn", "main:app"], uvicorn), port(8001));
        assert_eq!(script("ERROR:    [Errno 98] error while attempting to bind on address ('::1', 8002, 0, 0): address already in use"), port(8002));
        assert_eq!(script("Address already in use\nPort 5000 is in use by another program. Either identify and stop that program, or start the server with a different port."), port(5000));
        let node = "node:net:1908\n      throw ex;\nError: listen EADDRINUSE: address already in use :::3000\n    at Server.setupListenHandle [as _listen2] (node:net:1908:16) {\n  code: 'EADDRINUSE',\n  errno: -4091,\n  address: '::',\n  port: 3000\n}\n\nNode.js v22.1.0\n";
        assert_eq!(run(RunKind::Node, &["server.js"], node), port(3000));
        assert_eq!(script("Error: listen EADDRINUSE: address already in use 127.0.0.1:3001"), port(3001));
    }

    #[test]
    fn ports_the_message_leaves_out() {
        let port = |p| Some(Failure::PortInUse(p));
        assert_eq!(run(RunKind::Django, &["manage.py", "runserver", "0.0.0.0:8080"], "Error: That port is already in use."), port(8080));
        assert_eq!(run(RunKind::Django, &["manage.py", "runserver"], "Error: That port is already in use."), port(8000));
        let win = "OSError: [WinError 10048] Only one usage of each socket address is normally permitted";
        assert_eq!(run(RunKind::Python, &["-m", "http.server", "9000"], win), port(9000));
        assert_eq!(run(RunKind::Python, &["-m", "http.server"], win), port(8000));
        assert_eq!(run(RunKind::Python, &["app.py", "--port", "7000"], win), port(7000));
        let trace = |source: &str| format!("Traceback (most recent call last):\n  File \"a.py\", line 3, in <module>\n    {source}\n    ~~~~^^^^\n{win}\n");
        assert_eq!(script(&trace("s.bind((\"127.0.0.1\", 8765))")), port(8765));
        assert_eq!(script(&trace("HTTPServer(('', 8766), Handler).serve_forever()")), port(8766));
        assert_eq!(script(&trace("app.run(host, port = 8767)")), port(8767));
        // Nothing names the port: nothing is said.
        assert_eq!(script(&trace("s.bind((HOST, PORT))")), None);
        assert_eq!(script(&trace("open_all(1, 80)")), None);
    }
}
