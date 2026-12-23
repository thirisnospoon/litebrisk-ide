use super::*;
use std::collections::HashMap;

const ROOT: &str = if cfg!(windows) { r"C:\my shop" } else { "/home/x/my shop" };

fn path(file: &str) -> String {
    Path::new(ROOT).join(file).display().to_string()
}

fn sentences(t: &Traceback, sources: &[(&str, &str)], files: &[&str]) -> String {
    let texts: HashMap<PathBuf, String> = sources.iter().map(|(f, t)| (path(f).into(), t.to_string())).collect();
    let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
    let facts = Facts {
        root: Path::new(ROOT),
        cwd: Path::new(ROOT),
        files: &files,
        read: &|p| texts.get(p).cloned(),
        is_stdlib: &|m| matches!(m, "random" | "os" | "email"),
    };
    explain(t, &facts).iter().map(Sentence::text).collect::<Vec<_>>().join(" ")
}

/// The explanation of `error` raised on the line of `source` that ends with `# here`.
fn said(source: &str, error: &str) -> String {
    let (line, code) = source.lines().enumerate().find(|(_, l)| l.ends_with("# here")).map(|(i, l)| (i + 1, l.trim())).unwrap();
    let output = format!("Traceback (most recent call last):\n  File \"{}\", line {line}, in f\n    {code}\n{error}\n", path("app.py"));
    sentences(&traceback::last(&output).unwrap(), &[("app.py", source)], &[])
}

/// The same with an installed or standard file that raised it.
fn said_in(library: &str, source: &str, error: &str) -> String {
    let (line, code) = source.lines().enumerate().find(|(_, l)| l.ends_with("# here")).map(|(i, l)| (i + 1, l.trim())).unwrap();
    let output = format!("Traceback (most recent call last):\n  File \"{}\", line {line}, in f\n    {code}\n  File \"{library}\", line 9, in g\n    x\n{error}\n", path("app.py"));
    sentences(&traceback::last(&output).unwrap(), &[("app.py", source)], &[])
}

const NONE: &str = "AttributeError: 'NoneType' object has no attribute 'go'";

#[test]
fn none_and_where_it_came_from() {
    assert_eq!(said("def load(a):\n    if a:\n        return a\n\nx = load(0)\nx.go()  # here", NONE), "`x` is None: it is what `load()` returned on line 5. `load()` (line 1) can end without a `return`, and then it gives None.");
    assert_eq!(said("def load():\n    print(1)\nload().go()  # here", NONE), "`load()` returned None here. `load()` (line 1) has no `return` with a value, so it always gives None.");
    assert_eq!(said("x = re.match(p, s)\nx.go()  # here", NONE), "`x` is None: it is what `re.match()` returned on line 1. `re.match()` gives None when nothing matches.");
    assert_eq!(said("x = items.sort()\nx.go()  # here", NONE), "`x` is None: it is what `items.sort()` returned on line 1. Methods such as `sort()` change the object itself and return nothing.");
    assert_eq!(said("def f(x):\n    x.go()  # here", NONE), "`x` is None on this line.");
    assert_eq!(said("self.db.go()  # here", NONE), "`self.db` is None on this line.");
    // Which of the two it was is not known.
    assert_eq!(said("a.go(b.go())  # here", NONE), "");
    assert_eq!(said_in("/usr/lib/python3.12/x.py", "a.go()  # here", NONE), "");
    assert_eq!(said("x[0]  # here", "TypeError: 'NoneType' object is not subscriptable"), "`x` is None on this line.");
    assert_eq!(said("for i in x:  # here\n    pass", "TypeError: 'NoneType' object is not iterable"), "`x` is None on this line.");
    assert_eq!(said("a, b = f()  # here", "TypeError: cannot unpack non-iterable NoneType object"), "`f()` returned None here.");
    assert_eq!(said("a + b  # here", "TypeError: unsupported operand type(s) for +: 'int' and 'NoneType'"), "`b` is None on this line.");
}

#[test]
fn an_edited_or_unread_file_is_not_quoted() {
    let output = format!("Traceback (most recent call last):\n  File \"{}\", line 1, in f\n    x.go()\n{NONE}\n", path("app.py"));
    let t = traceback::last(&output).unwrap();
    assert_eq!(sentences(&t, &[("app.py", "y = 1\nx.go()\n")], &[]), "");
    assert_eq!(sentences(&t, &[], &[]), "");
}

#[test]
fn coroutines() {
    let await_it = "`fetch()` is asynchronous and gives a coroutine until it is awaited: `await fetch()`.";
    assert_eq!(said("fetch().go()  # here", "AttributeError: 'coroutine' object has no attribute 'go'"), await_it);
    assert_eq!(said("fetch()['a']  # here", "TypeError: 'coroutine' object is not subscriptable"), await_it);
    assert!(said("r.go()  # here", "AttributeError: 'coroutine' object has no attribute 'go'").contains("without `await`"));
    assert!(said("await f()  # here", "TypeError: object int can't be used in 'await' expression").contains("`int`"));
    assert!(said("await f()  # here", "TypeError: 'int' object can't be awaited").is_empty());
}

#[test]
fn keys_and_indexes() {
    assert_eq!(said("d['a']  # here", "KeyError: 'a'"), "`d` has no key `'a'`. `d.get('a')` gives None for a missing key instead.");
    assert_eq!(said("load()['a']  # here", "KeyError: 'a'"), "What `load()` returned has no key `'a'`.");
    assert_eq!(said("raise KeyError(names[0])  # here", "KeyError: 'a'"), "");
    assert_eq!(said("d['a']['b']  # here", "KeyError: 'a'"), "");
    assert_eq!(said_in("<frozen os>", "os.environ['TOKEN']  # here", "KeyError: 'TOKEN'"), "The environment variable `TOKEN` is not set for this run.");
    assert_eq!(said_in("/x/site-packages/pandas/core/frame.py", "df['a']  # here", "KeyError: 'a'"), "");
    let range = "IndexError: list index out of range";
    assert_eq!(said("a[3]  # here", range), "`a[3]` is element number 4, and `a` has fewer.");
    assert_eq!(said("a[0]  # here", range), "`a` is empty, so it has no first element.");
    assert!(said("a[len(a)]  # here", range).contains("`a[-1]`"));
    assert_eq!(said("a[i + 1]  # here", range), "`i + 1` is past the end of `a` here. Counting starts at 0.");
    assert!(said("sys.argv[2]  # here", range).contains("fewer than 2 parameters"));
    assert_eq!(said("f()[1]  # here", range), "");
}

#[test]
fn arguments_and_types() {
    let class = "class Cart:\n    def total():\n        pass\nCart().total()  # here";
    let text = said(class, "TypeError: Cart.total() takes 0 positional arguments but 1 was given");
    assert_eq!(text, "The method `total()` (line 2) has no `self`. Python passes the object as the first argument: `def total(self, …)`.");
    assert_eq!(said(class, "TypeError: total() takes 0 positional arguments but 1 was given"), text);
    assert_eq!(said("f(1)  # here", "TypeError: f() takes 0 positional arguments but 1 was given"), "");
    assert!(said("Cart.total()  # here", "TypeError: Cart.total() missing 1 required positional argument: 'self'").contains("`Cart().total()`"));
    assert_eq!(said("f(a=1)  # here", "TypeError: f() got an unexpected keyword argument 'a'"), "`f()` has no parameter named `a`.");
    for (code, error) in [("'a' + 1", "can only concatenate str (not \"int\") to str"), ("1 + 'a'", "unsupported operand type(s) for +: 'int' and 'str'"), ("1 < 'a'", "'<' not supported between instances of 'int' and 'str'")] {
        assert!(said(&format!("{code}  # here"), &format!("TypeError: {error}")).contains("a text and a number"), "{error}");
    }
    assert_eq!(said("a + b  # here", "TypeError: unsupported operand type(s) for +: 'dict' and 'str'"), "");
    assert_eq!(said("total()  # here", "TypeError: 'int' object is not callable"), "`total` is a `int` here, not a function, so it cannot be called.");
    assert!(said("json.dumps(x)  # here", "TypeError: Object of type datetime is not JSON serializable").contains("`datetime`"));
    assert!(said("{[1]: 2}  # here", "TypeError: unhashable type: 'list'").contains("`tuple`"));
}

#[test]
fn imports() {
    let module = |error: &str, files: &[&str]| {
        let t = Traceback { frames: vec![TraceFrame { file: path("app.py"), line: 1, function: "<module>".into(), code: "import x".into() }], kind: "ModuleNotFoundError".into(), message: error.into(), text: String::new() };
        sentences(&t, &[], files)
    };
    assert_eq!(module("No module named 'requests'", &["app.py"]), "`requests` is not installed for the Python that ran this.");
    assert_eq!(module("No module named 'cv2'", &["app.py"]), "`cv2` is not installed for the Python that ran this. Its package is called `opencv-python`.");
    assert!(module("No module named 'helpers'", &["lib/helpers.py"]).contains("is in the project"));
    assert!(module("No module named 'distutils'", &[]).contains("no longer a part of Python"));
    assert_eq!(module("No module named '_ssl'", &[]), "");
    assert!(module("No module named 'email.mime'; 'email' is not a package", &["email.py"]).contains("your file `email.py`"));
    assert!(module("No module named 'app.db'; 'app' is not a package", &["app.py"]).contains("a single file"));
}

#[test]
fn circles_and_hidden_modules() {
    let frame = |f: &str| format!("  File \"{}\", line 1, in <module>\n    import x\n", path(f));
    let import = "ImportError: cannot import name 'User' from partially initialized module 'shop.models' (most likely due to a circular import)";
    let output = format!("Traceback (most recent call last):\n{}{}{}{import}\n", frame("main.py"), frame("shop/models.py"), frame("shop/cart.py"));
    let text = sentences(&traceback::last(&output).unwrap(), &[], &["main.py"]);
    assert!(text.starts_with("These files import one another: shop/models.py → shop/cart.py → shop/models.py. `shop.models` has not reached"), "{text}");
    // The project's own random.py: a circle too, but that is not the reason.
    let output = format!("Traceback (most recent call last):\n{}AttributeError: partially initialized module 'random' has no attribute 'randint' (most likely due to a circular import)\n", frame("random.py").repeat(2));
    let t = traceback::last(&output).unwrap();
    assert_eq!(sentences(&t, &[], &["random.py"]), "Python imports your file `random.py` instead of its own module `random`. Rename the file.");
    assert_eq!(sentences(&t, &[], &["lib/random.py"]), "");
}

#[test]
fn names() {
    let text = said("n = 0\ndef add():\n    n += 1  # here", "UnboundLocalError: cannot access local variable 'n' where it is not associated with a value");
    assert!(text.contains("Line 3 gives `n` a value") && text.contains("`global n`"), "{text}");
    let text = said("def add(a):\n    if a:\n        n = 1\n    return n  # here", "UnboundLocalError: local variable 'n' referenced before assignment");
    assert_eq!(text, "`n` gets its value on line 3, and this line ran without that one.");
    assert_eq!(said("x = true  # here", "NameError: name 'true' is not defined. Did you mean: 'True'?"), "Python writes `true` as `True`.");
    assert!(said("os.getcwd()  # here", "NameError: name 'os' is not defined. Did you forget to import 'os'?").contains("`import os`"));
    assert_eq!(said("totl  # here", "NameError: name 'totl' is not defined"), "");
}

#[test]
fn while_running() {
    assert!(said("for k in d:  # here\n    pass", "RuntimeError: dictionary changed size during iteration").contains("a copy"));
    assert_eq!(said("x  # here", "RuntimeError: something else"), "");
    assert_eq!(said("a / len(b)  # here", "ZeroDivisionError: division by zero"), "`len()` returned 0, and nothing can be divided by it.");
    assert_eq!(said("a / n  # here", "ZeroDivisionError: division by zero"), "`n` is 0 here, and nothing can be divided by it.");
    assert_eq!(said("a / n / m  # here", "ZeroDivisionError: division by zero"), "");
    let deep = format!("Traceback (most recent call last):\n{}RecursionError: maximum recursion depth exceeded\n", format!("  File \"{}\", line 2, in walk\n    walk()\n", path("app.py")).repeat(3));
    assert!(sentences(&traceback::last(&deep).unwrap(), &[], &[]).contains("`walk()` calls itself"));
    assert!(said("int(x)  # here", "ValueError: invalid literal for int() with base 10: '3.5'").contains("`float()`"));
    assert!(said("int(x)  # here", "ValueError: invalid literal for int() with base 10: ''").contains("empty"));
    assert!(said("float(x)  # here", "ValueError: could not convert string to float: '3,5'").contains("comma"));
    assert_eq!(said("a, b = x  # here", "ValueError: too many values to unpack (expected 2, got 3)"), "There are only 2 names on the left, and more values than that.");
    assert_eq!(said("a, b = x  # here", "ValueError: not enough values to unpack (expected 2, got 1)"), "There are 2 names on the left for only 1 values.");
    assert_eq!(said("f()  # here", "ValueError: bad"), "");
}

#[test]
fn encodings_and_json() {
    let charmap = "UnicodeDecodeError: 'charmap' codec can't decode byte 0x98 in position 10: character maps to <undefined>";
    let text = said_in("C:/Python312/Lib/encodings/cp1251.py", "t = open(p).read()  # here", charmap);
    assert_eq!(text, "The data is not text in the encoding `cp1251` it is read with. No encoding is given on this line, so Python takes the system's. Most files are `encoding=\"utf-8\"`.");
    assert!(!said_in("C:/Python312/Lib/encodings/cp1251.py", "t = f.read()  # here", charmap).contains("No encoding"));
    assert_eq!(said("t = f.read()  # here", charmap), "");
    let print = said_in("C:/Python312/Lib/encodings/cp1252.py", "print(x)  # here", "UnicodeEncodeError: 'charmap' codec can't encode character '\\u2713' in position 0: character maps to <undefined>");
    assert!(print.contains("`cp1252` has no character “✓”") && print.contains("PYTHONUTF8=1"), "{print}");
    let json = |m: &str| said_in("/usr/lib/python3.12/json/decoder.py", "json.loads(x)  # here", &format!("json.decoder.JSONDecodeError: {m}"));
    assert!(json("Expecting value: line 1 column 1 (char 0)").contains("HTML"));
    assert!(json("Expecting value: line 3 column 5 (char 40)").contains("broken (line 3, column 5)."));
    assert!(json("Extra data: line 2 column 1 (char 20)").contains("(line 2, column 1)"));
}

#[test]
fn files_and_the_network() {
    let said_with = |error: &str, files: &[&str]| {
        let output = format!("Traceback (most recent call last):\n  File \"{}\", line 1, in f\n    open(p)\n{error}\n", path("app.py"));
        sentences(&traceback::last(&output).unwrap(), &[], files)
    };
    let missing = "FileNotFoundError: [Errno 2] No such file or directory: 'data.csv'";
    assert_eq!(said_with(missing, &["src/data.csv"]), "There is no `data.csv` in the folder the program runs in (`.`). The project has it in another place: `src/data.csv`.");
    assert!(!said_with(missing, &["a/data.csv", "b/data.csv"]).contains("another place"));
    assert_eq!(said_with("FileNotFoundError: [Errno 2] No such file or directory: '/etc/x'", &[]), "");
    assert_eq!(said_with("PermissionError: [Errno 13] Permission denied: 'data'", &["data/a.csv"]), "`data` is a folder, and the program opens it as a file.");
    assert!(said_with("PermissionError: [WinError 32] The process cannot access the file: 'C:\\\\x.txt'", &[]).contains("`C:\\x.txt` open"));
    assert!(said_with("requests.exceptions.ConnectionError: HTTPConnectionPool(host='localhost', port=8000): Max retries exceeded with url: / (Caused by NewConnectionError(': [WinError 10061] No connection'))", &[]).contains("`localhost:8000`"));
    assert!(said_with("psycopg.OperationalError: connection to server at \"127.0.0.1\", port 5432 failed: Connection refused", &[]).contains("PostgreSQL"));
    assert!(said_with("redis.exceptions.ConnectionError: Error 10061 connecting to localhost:6379. [WinError 10061] refused", &[]).contains("Redis"));
    assert!(said_with("ConnectionRefusedError: [Errno 111] Connection refused", &[]).contains("Is the server started?"));
    assert!(said_with("socket.gaierror: [Errno 11001] getaddrinfo failed", &[]).contains("name of the server"));
}

#[test]
fn values_cannot_play_tricks() {
    let s = say(mark("`{name}` has no key `{key}`."), &[("name", "{key}`x"), ("key", "a\nb{name}")]);
    assert_eq!(s.text(), "`{key}'x` has no key `a b{name}`.");
    let long = "ї".repeat(500);
    assert!(said("d[k]  # here", &format!("KeyError: '{long}'")).chars().count() < 400);
    // A message in the system's language, and none at all.
    assert_eq!(said("d[k]  # here", "OSError: Не вдалося"), "");
    assert_eq!(said("x  # here", "KeyboardInterrupt"), "");
}
