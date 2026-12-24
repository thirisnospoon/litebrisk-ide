use super::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

fn seen(value: serde_json::Value) -> Seen {
    let mut all = serde_json::json!({
        "at": 1, "pid": 2, "ms": 3.5, "method": "GET", "path": "/", "scheme": "http", "server": ["127.0.0.1", 8000],
        "headers": [], "body": "", "whole": true, "status": 200, "error": null, "handler": null, "route": null,
        "user": null, "refused": null,
    });
    all.as_object_mut().unwrap().extend(value.as_object().unwrap().clone());
    serde_json::from_value(all).unwrap()
}

fn problem(value: serde_json::Value) -> Problem {
    serde_json::from_value(value).unwrap()
}

#[test]
fn a_repeated_statement_is_n_plus_one() {
    let s = seen(serde_json::json!({ "sql": [["/p/a.py", 7, "SELECT 1", 5, 2.0], ["/p/a.py", 7, "SELECT 2", 1, 1.0], ["/p/a.py", 9, "SELECT 1", 4, 1.0], ["", 0, "PRAGMA", 9, 1.0]] }));
    assert_eq!((s.queries(), s.sql_ms()), (19, 5.0));
    let by_line = s.sql_by_line();
    let lines = &by_line[Path::new("/p/a.py")];
    assert_eq!(lines[&6], LineSql { queries: 6, ms: 3.0, same: 5 });
    assert!(lines[&6].is_n_plus_one() && !lines[&8].is_n_plus_one());
    assert_eq!(by_line.len(), 1, "a statement from no line of the project has no place");
}

#[test]
fn the_log_is_bounded_and_forgets_the_lines_with_the_request() {
    let mut log = Log::default();
    let first = log.add(seen(serde_json::json!({ "sql": [["/p/old.py", 1, "SELECT 1", 1, 1.0]] })));
    assert!(log.sql_files().any(|(f, _)| f == Path::new("/p/old.py")));
    for _ in 0..MAX_KEPT {
        log.add(seen(serde_json::json!({})));
    }
    assert_eq!(log.len(), MAX_KEPT);
    assert!(log.get(first).is_none() && log.sql_files().next().is_none());
    let (id, _) = log.at(3).unwrap();
    assert_eq!(log.position(id), Some(3));

    let big = "61".repeat(64 << 10);
    for _ in 0..400 {
        log.add(seen(serde_json::json!({ "body": big })));
    }
    assert!(log.bytes <= MAX_BYTES && log.len() > 100, "{} in {}", log.len(), log.bytes);
}

#[test]
fn secrets_are_not_shown() {
    let s = seen(serde_json::json!({
        "path": "/in?token=abc&page=2",
        "headers": [["Cookie", "sessionid=abc"], ["Authorization", "Bearer abc"], ["Content-Type", "application/json"]],
        "body": hex(br#"{"name":"x","author":"Lem","user":{"password":"abc","api_key":"abc"},"cards":[{"cvv":"abc"}]}"#),
    }));
    let shown::Body::Text(body) = shown::body(&s) else { panic!("no body") };
    let all = format!("{}{:?}{body}", shown::path(&s), shown::headers(&s));
    assert!(!all.contains("abc"), "{all}");
    assert!(all.contains("page=2") && body.contains("Lem"), "{all}");

    let form = seen(serde_json::json!({ "headers": [["content-type", "application/x-www-form-urlencoded; charset=utf-8"]], "body": hex("title=%D1%97+a&password=abc&bad=%4".as_bytes()) }));
    let shown::Body::Text(body) = shown::body(&form) else { panic!("no body") };
    assert_eq!(body, "title = ї a\npassword = •••\nbad = %4");

    for (kind, text) in [("multipart/form-data; boundary=x", "password=abc"), ("application/json", "{\"password\": \"abc\"")] {
        let s = seen(serde_json::json!({ "headers": [["Content-Type", kind]], "body": hex(text.as_bytes()) }));
        assert!(matches!(shown::body(&s), shown::Body::Hidden(_, n) if n == text.len()));
    }

    let p = problem(serde_json::json!({ "in": "body", "field": ["password"], "type": "x", "msg": "'abc' is too weak", "got": "'abc'" }));
    assert_eq!((shown::got(&p).as_deref(), shown::message(&p).as_str()), (Some("•••"), "'•••' is too weak"));
    let whole = problem(serde_json::json!({ "in": "body", "type": "x", "got": "{'password': 'abc'}" }));
    assert_eq!(shown::got(&whole).as_deref(), Some("•••"));
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn problems_in_plain_words() {
    let p = problem(serde_json::json!({ "in": "body", "field": ["items", 0, "price"], "type": "greater_than", "ctx": { "gt": "0" } }));
    assert_eq!(p.path(), "items[0].price");
    assert_eq!(sentence(&p).unwrap().text(), "A value greater than 0 was expected.");
    let p = problem(serde_json::json!({ "type": "literal_error", "ctx": { "expected": "\"'a' or 'b'\"" } }));
    assert_eq!(sentence(&p).unwrap().text(), "One of these was expected: 'a' or 'b'.");
    let django = problem(serde_json::json!({ "type": "max_length", "ctx": { "limit_value": "5", "show_value": "9" } }));
    assert_eq!(sentence(&django).unwrap().text(), "Text of at most 5 characters was expected.");
    // REST framework tells the limit only in its message.
    assert!(sentence(&problem(serde_json::json!({ "type": "max_length" }))).is_none());
    assert!(sentence(&problem(serde_json::json!({ "type": "my_own_check" }))).is_none());
}

#[test]
fn sending_again() {
    let s = seen(serde_json::json!({
        "method": "POST", "path": "/a?b=1", "server": ["::1", 8001], "body": "7b7d",
        "headers": [["Host", "x"], ["Content-Length", "2"], ["Connection", "close"], ["X-A", "1"]],
    }));
    assert!(s.changes_data() && !seen(serde_json::json!({})).changes_data());
    assert_eq!(s.url().as_deref(), Some("http://[::1]:8001/a?b=1"));
    assert_eq!(s.headers_again(), [("Host".into(), "x".into()), ("X-A".to_string(), "1".to_string())]);
    assert_eq!(s.body, b"{}");
    assert!(seen(serde_json::json!({ "server": [] })).url().is_none());
    assert!(serde_json::from_value::<Seen>(serde_json::json!({ "body": "7" })).is_err());
}

#[test]
fn which_configurations_are_servers() {
    let script = |text: &'static str| move |_: &Path| Some(text.to_string());
    let of = |kind, target: &str, parameters: &str, module| RunConfig { kind, target: target.into(), parameters: parameters.into(), module, ..Default::default() };
    let root = Path::new("/p");
    let none = |_: &Path| None;
    assert!(is_server(&of(RunKind::FastApi, "main:app", "", false), root, &none));
    assert!(is_server(&of(RunKind::Python, "uvicorn", "main:app", true), root, &none));
    assert!(!is_server(&of(RunKind::Python, "http.server", "", true), root, &none));
    assert!(is_server(&of(RunKind::Python, "main.py", "", false), root, &script("import uvicorn\nuvicorn.run(app)\n")));
    assert!(!is_server(&of(RunKind::Python, "main.py", "", false), root, &script("print(1)")));
    assert!(is_server(&of(RunKind::Python, "manage.py", "runserver 8001", false), root, &none));
    assert!(!is_server(&of(RunKind::Python, "manage.py", "migrate", false), root, &script("app.run(")));
    assert!(!is_server(&of(RunKind::Pytest, "tests", "", false), root, &script("uvicorn.run(")));
}

#[test]
fn a_run_for_the_debugger_has_one_process() {
    let of = |kind, target: &str, parameters: &str, module| {
        let cfg = RunConfig { kind, target: target.into(), parameters: parameters.into(), module, ..Default::default() };
        without_reloader(&cfg).parameters
    };
    assert_eq!(of(RunKind::FastApi, "main:app", "--reload --port 8001 --workers 4 --reload-dir=src", false), "--port 8001");
    assert_eq!(of(RunKind::Flask, "app", "--debug", false), "--debug --no-reload");
    assert_eq!(of(RunKind::Django, "manage.py", "runserver --noreload", false), "runserver --noreload");
    assert_eq!(of(RunKind::Python, "manage.py", "runserver 8001 --settings \"my site.dev\"", false), "runserver 8001 --settings \"my site.dev\" --noreload");
}

#[test]
fn a_definition_is_found_after_the_file_changed() {
    let text = "import x\n\n\n@app.get('/')\ndef index():\n    return 1\n\n\nclass Books(View):\n    title: str\n    pages: int = 0\n\n    @login\n    def get(self, request):\n        '''Doc.'''\n        # Why.\n        return 2\n\n\ndef make():\n    def index(q: int, page=1):\n        global a\n        return 3\n\n\ndef index():\n    '''Only this.'''\n";
    let at = |name, near| place::find(text, name, near).map(|f| (f.line, f.first));
    assert_eq!(at("index", 3), Some((4, Some(5))));
    assert_eq!(at("index", 24), Some((25, Some(26))), "the nearest of two");
    assert_eq!(at("Books.get", 1), Some((13, Some(16))));
    assert_eq!(at("make.<locals>.index", 1), Some((20, Some(22))));
    assert_eq!(at("Books", 1), Some((8, None)));
    assert_eq!(at("gone", 1), None);
    assert_eq!(place::field(text, "Books", "pages", 1), Some(10));
    assert_eq!(place::field(text, "Books", "price", 1), Some(8));
    assert_eq!(place::field(text, "make.<locals>.index", "page", 1), Some(20));
    assert_eq!(place::find("def broken(:\n  (", "x", 1), None);
}

/// A server that answers a test without Python: what a hook does on the wire.
#[test]
fn only_the_run_itself_is_heard() {
    let listener = Listener::start().unwrap();
    let (tx, rx) = channel();
    let watch = listener.watch(move |e| drop(tx.send(e))).unwrap();
    let address = watch.address();
    let [port, token, proof] = address.split(':').collect::<Vec<_>>()[..] else { panic!("{address}") };
    let port: u16 = port.parse().unwrap();

    let mut stranger = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stranger.write_all(b"{\"token\":\"guess\",\"pid\":1}\n").unwrap();
    let mut told = Vec::new();
    let _ = stranger.read_to_end(&mut told);
    assert!(told.is_empty(), "a stranger is told nothing");
    assert!(!watch.is_live());
    assert_eq!(watch.users("").unwrap_err(), Refusal::NotRunning);

    let mut hook = TcpStream::connect(("127.0.0.1", port)).unwrap();
    hook.write_all(format!("{{\"token\":\"{token}\",\"pid\":1}}\nnot json\n{{\"ev\":\"request\"}}\n").as_bytes()).unwrap();
    let mut answer = vec![0; proof.len() + 1];
    hook.read_exact(&mut answer).unwrap();
    assert_eq!(answer, format!("{proof}\n").as_bytes());
    assert!(matches!(rx.recv_timeout(WAIT), Ok(Event::Connected)));
    drop(hook);
    assert!(matches!(rx.recv_timeout(WAIT), Ok(Event::Gone)), "what is not a request is passed over");
}

const WAIT: Duration = Duration::from_secs(60);

fn python() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["python.exe"] } else { &["python3", "python"] };
    let dirs: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH")?).collect();
    let all = dirs.iter().filter(|d| !d.to_string_lossy().contains("WindowsApps")).flat_map(|d| names.iter().map(move |n| d.join(n)));
    all.filter(|p| p.is_file()).find(|p| platform::process::command(p).args(["-c", "import sys; sys.exit(sys.version_info < (3, 8))"]).status().is_ok_and(|s| s.success()))
}

fn unpack(text: &str, to: &Path) {
    for part in text.split("\n=== ").skip(1) {
        let (name, body) = part.split_once('\n').unwrap_or((part, ""));
        let file = to.join(name.trim());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, body).unwrap();
    }
}

struct Server {
    child: std::process::Child,
    folder: PathBuf,
    port: u16,
    watch: Watch,
    events: Receiver<Event>,
    _listener: Listener,
}

impl Drop for Server {
    fn drop(&mut self) {
        platform::process::kill_tree(&mut self.child);
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Server {
    /// The site on the stand-in for Django; None without a Python.
    fn start(name: &str, debug: bool) -> Option<Server> {
        let Some(python) = python() else {
            eprintln!("no Python on PATH: not tried");
            return None;
        };
        let folder = std::env::temp_dir().join(format!("litebrisk-requests-{name} ї-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let (site, packages, hook) = (folder.join("site"), folder.join("packages"), folder.join("hook"));
        unpack(include_str!("django_standin.txt"), &packages);
        unpack(include_str!("standin_site.txt"), &site);
        std::fs::create_dir_all(&hook).unwrap();
        std::fs::write(hook.join("sitecustomize.py"), BOOT).unwrap();
        std::fs::write(hook.join("watch.py"), WATCH).unwrap();
        let listener = Listener::start().unwrap();
        let (tx, events) = channel();
        let watch = listener.watch(move |e| drop(tx.send(e))).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut c = platform::process::command(python);
        c.args(["-B", "manage.py", "runserver", &port.to_string()]).current_dir(&site);
        c.env("PYTHONPATH", std::env::join_paths([&hook, &packages]).unwrap());
        c.env(VAR, watch.address()).env(ROOT_VAR, &site).env("SHOP_DEBUG", if debug { "1" } else { "0" });
        c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let child = c.spawn().unwrap();
        let server = Server { child, folder, port, watch, events, _listener: listener };
        assert!(matches!(server.events.recv_timeout(WAIT), Ok(Event::Connected)));
        Some(server)
    }

    /// The status of the answer, its body and what the hook told of the request.
    fn send(&self, method: &str, path: &str, headers: &str, body: &str) -> (String, String, Seen) {
        // The hook is there before the server listens.
        let mut stream = (0..600)
            .find_map(|_| TcpStream::connect(("127.0.0.1", self.port)).ok().or_else(|| (std::thread::sleep(Duration::from_millis(50)), None).1))
            .expect("the server listens");
        let length = body.len();
        write!(stream, "{method} {path} HTTP/1.0\r\nHost: shop\r\nContent-Length: {length}\r\n{headers}\r\n{body}").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().to_string();
        loop {
            if let Event::Request(seen) = self.events.recv_timeout(WAIT).unwrap() {
                return (status, body.to_string(), *seen);
            }
        }
    }
}

#[test]
fn a_running_server_tells_its_requests() {
    let Some(server) = Server::start("told", true) else { return };
    let (status, body, seen) = server.send("GET", "/books", "Cookie: a=b\r\n", "");
    assert_eq!((status.as_str(), body.lines().count(), seen.status), ("200", 7, Some(200)));
    let handler = seen.handler.as_ref().unwrap();
    assert!(handler.name == "books" && handler.file.ends_with("views.py") && handler.line == 7, "{handler:?}");
    let names: Vec<&str> = seen.steps.iter().map(|s| s.place.name.as_str()).collect();
    assert_eq!(names, ["Timing", "CsrfViewMiddleware", "AuthenticationMiddleware", "closed"]);
    assert_eq!(seen.queries(), 8);
    let repeated: Vec<&Sql> = seen.sql.iter().filter(|s| s.is_n_plus_one()).collect();
    assert!(matches!(repeated[..], [s] if s.count == 7 && s.file.ends_with("models.py") && s.line == 15), "{repeated:?}");
    assert!(seen.whole && seen.headers.iter().any(|h| h.0 == "Cookie"));

    let (status, _, seen) = server.send("GET", "/closed", "", "");
    assert_eq!((status.as_str(), &seen.handler), ("403", &None));
    let last = seen.steps.last().unwrap();
    assert!(last.place.name == "closed" && last.answered);

    let bad = "title=toolong&pages=x&password=hunter2";
    let (status, _, seen) = server.send("POST", "/add", "X-CSRFToken: 1\r\n", bad);
    assert_eq!((status.as_str(), seen.body.as_slice()), ("400", bad.as_bytes()));
    assert_eq!(seen.handler.as_ref().unwrap().name, "AddBook.post");
    let codes: Vec<(String, &str)> = seen.problems.iter().map(|p| (p.path(), p.code.as_str())).collect();
    assert_eq!(codes, [("title".into(), "max_length"), ("pages".into(), "invalid"), ("password".into(), "max_length")]);
    let model = seen.problems[0].model.as_ref().unwrap();
    assert!(model.name == "BookForm" && model.field == "title" && model.file.ends_with("forms.py"), "{model:?}");

    let (status, _, seen) = server.send("GET", "/authors/3?q=%D1%97", "", "");
    assert_eq!((status.as_str(), seen.path.as_str(), seen.route.as_deref()), ("200", "/authors/3?q=%D1%97", Some("authors/<int:pk>")));
    assert!(server.watch.listens_on(server.port) && !server.watch.listens_on(1));
}

#[test]
fn a_ticket_signs_in_once_and_for_one_request() {
    let Some(server) = Server::start("users", true) else { return };
    // The hook is there before the site has made its tables: an answer means they are ready.
    server.send("GET", "/me", "", "");
    let user = |id: &str, name: &str, high| User { id: id.into(), name: name.into(), superuser: high, staff: high };
    assert_eq!(server.watch.users(""), Ok(Users::List(vec![user("1", "admin", true), user("2", "олена", false)])));
    assert_eq!(server.watch.users("оле"), Ok(Users::List(vec![user("2", "олена", false)])));
    let ticket = |id, method, path| format!("{SIGN_IN_HEADER}: {}\r\n", server.watch.ticket(id, method, path).unwrap());

    let good = ticket("2", "GET", "/me");
    let (_, body, seen) = server.send("GET", "/me", &good, "");
    assert_eq!((body.as_str(), seen.signed_in), ("олена", true));
    assert!(!seen.headers.iter().any(|h| h.0.eq_ignore_ascii_case(SIGN_IN_HEADER)), "the ticket is not kept");
    assert_eq!(server.send("GET", "/me", &good, "").1, "nobody", "used already");
    assert_eq!(server.send("GET", "/me?x=1", &ticket("2", "GET", "/me"), "").1, "nobody", "another address");
    assert_eq!(server.send("POST", "/add", &ticket("2", "POST", "/add"), "title=a&pages=1").1, "added as олена", "without a CSRF token");
    let forwarded = ticket("1", "GET", "/me") + "X-Forwarded-For: 10.0.0.1\r\n";
    assert_eq!(server.send("GET", "/me", &forwarded, "").1, "nobody", "through a proxy");
    let (_, body, seen) = server.send("GET", "/me", &ticket("77", "GET", "/me"), "");
    assert_eq!((body.as_str(), seen.refused.as_deref()), ("nobody", Some("user")));
}

#[test]
fn nobody_is_signed_in_without_the_debug_mode() {
    let Some(server) = Server::start("live", false) else { return };
    server.send("GET", "/me", "", "");
    assert_eq!(server.watch.users(""), Err(Refusal::Debug));
    assert_eq!(server.watch.ticket("1", "GET", "/me"), Err(Refusal::Debug));
}

/// The errors of nested serializers and of lists, on a stand-in for REST framework's classes.
#[test]
fn refused_input_of_serializers() {
    let Some(python) = python() else { return };
    let folder = std::env::temp_dir().join(format!("litebrisk-requests-serializers-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("watch.py"), WATCH).unwrap();
    let out = platform::process::command(python).args(["-B", "-c", include_str!("serializers_standin.py")]).current_dir(&folder).output().unwrap();
    let _ = std::fs::remove_dir_all(&folder);
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let expected = serde_json::json!([
        [false, [
            [["title"], "max_length", "'toolong'", "BookSerializer", "title"],
            [["author", "name"], "max_length", "'xxxxxxxxx'", "Author", "name"],
            [["pages"], "required", null, "BookSerializer", "pages"],
            [[], "invalid", null, "BookSerializer", ""],
        ]],
        "raised",
        [false, [[[1, "title"], "max_length", "'toolong'", "BookSerializer", "title"]]],
        [true, []],
    ]);
    assert_eq!(serde_json::Value::from(lines), expected, "{}", String::from_utf8_lossy(&out.stderr));
}
