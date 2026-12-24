//! Stopping when a value changes, and the history of a value. debugpy has nothing for it, so a small module (`changes.py`)
//! is put into the program by evaluating an expression while it is paused, and looks at the
//! watched values before each line of the user's code. It needs `sys.monitoring` (Python 3.12).

use crate::inject::{self, literal};
use crate::values::decode_hex_repr;
use serde_json::Value;

const MODULE: &str = include_str!("changes.py");
const NAME: &str = "_litebrisk_ide_changes";

fn module() -> String {
    inject::module(NAME, MODULE)
}

fn call(what: &str) -> String {
    inject::call(NAME, what)
}

/// Watches `expr` in the frame it is evaluated in; the reply is for [`added`].
pub fn add(id: u64, expr: &str) -> String {
    format!("{}.add({id}, {})", module(), literal(expr))
}

/// Records the values `expr` takes and stops the program when its function returns (when the
/// program ends, for a value that is not of one call); the reply is for [`added`].
pub fn record(id: u64, expr: &str) -> String {
    format!("{}.add({id}, {}, True)", module(), literal(expr))
}

/// What a recording has so far; the reply is for [`history_of`].
pub fn history(id: u64) -> String {
    call(&format!("history({id})"))
}

pub fn enable(id: u64, on: bool) -> String {
    call(&format!("enable({id}, {})", if on { "True" } else { "False" }))
}

pub fn remove(id: u64) -> String {
    call(&format!("remove({id})"))
}

/// Before the debugger leaves the program: it runs on at its own speed.
pub fn clear() -> String {
    call("clear()")
}

/// What happened since the last time; the reply is for [`news`].
pub fn take() -> String {
    call("take()")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub value: String,
    /// A variable of this function: the watch ends with the call.
    pub function: Option<String>,
    /// Only the lines of that function are looked at, else all of the user's code.
    pub only: bool,
}

/// Why a value cannot be watched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum No {
    /// Python is too old: its version.
    Version(String),
    /// A property: its value is computed when it is read.
    Computed,
    /// An item of something that is not a list, a dict or a deque.
    Items,
    /// Not a name, an attribute or an item.
    Expression,
    Missing,
    /// Other tools (profilers, coverage) use up `sys.monitoring`.
    Busy,
    Other(String),
}

pub fn added(reply: &str) -> Result<Added, No> {
    let v = json(reply).unwrap_or_default();
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    if let Some(value) = text("value") {
        return Ok(Added { value, function: text("function"), only: v.get("only").and_then(Value::as_bool).unwrap_or(false) });
    }
    let more = text("text").unwrap_or_default();
    Err(match text("error").as_deref() {
        Some("version") => No::Version(more),
        Some("computed") => No::Computed,
        Some("items") => No::Items,
        Some("expression") => No::Expression,
        Some("missing") => No::Missing,
        Some("busy") => No::Busy,
        Some(_) if !more.is_empty() => No::Other(more),
        _ => No::Other(reply.to_string()),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub value: String,
    /// The line that gave it this value, 1-based.
    pub path: String,
    pub line: usize,
}

impl Recorded {
    pub fn number(&self) -> Option<f64> {
        let text = match self.value.as_str() {
            "True" => "1",
            "False" => "0",
            // Decimal('1.5'), np.float64(1.5)
            v => v.split_once('(').and_then(|(_, rest)| rest.strip_suffix(')')).unwrap_or(v).trim_matches('\''),
        };
        // `parse` also takes words such as "inf"; those have no place on a graph.
        text.parse().ok().filter(|n: &f64| n.is_finite())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    /// How many values there were: `values` has the last ones only.
    pub total: usize,
    pub values: Vec<Recorded>,
}

pub fn history_of(reply: &str) -> Option<History> {
    let v = json(reply)?;
    let files: Vec<&str> = v.get("files")?.as_array()?.iter().filter_map(Value::as_str).collect();
    let values = v.get("values")?.as_array()?.iter().filter_map(|r| {
        let file = r.get(0)?.as_u64()? as usize;
        Some(Recorded { path: files.get(file)?.to_string(), line: r.get(1)?.as_u64()? as usize, value: r.get(2)?.as_str()?.to_string() })
    });
    Some(History { total: v.get("total")?.as_u64()? as usize, values: values.collect() })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    Changed {
        id: u64,
        old: String,
        new: String,
        /// The line that ran when it changed, 1-based.
        path: String,
        line: usize,
        thread: Option<String>,
    },
    /// The function returned: its variable is gone.
    Ended(u64),
}

pub fn news(reply: &str) -> Vec<News> {
    let Some(Value::Array(list)) = json(reply) else { return Vec::new() };
    list.iter()
        .filter_map(|n| {
            let id = n.get("id")?.as_u64()?;
            if n.get("ended").is_some() {
                return Some(News::Ended(id));
            }
            let text = |k: &str| n.get(k).and_then(Value::as_str).map(str::to_string);
            Some(News::Changed { id, old: text("old")?, new: text("new")?, path: text("path")?, line: n.get("line")?.as_u64()? as usize, thread: text("thread") })
        })
        .collect()
}

fn json(reply: &str) -> Option<Value> {
    serde_json::from_str(&decode_hex_repr(reply)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> String {
        format!("'{}'", s.bytes().map(|b| format!("{b:02x}")).collect::<String>())
    }

    #[test]
    fn replies() {
        let a = added(&hex(r#"{"value": "[1, 2]", "function": "главная", "only": false}"#));
        assert_eq!(a, Ok(Added { value: "[1, 2]".into(), function: Some("главная".into()), only: false }));
        assert_eq!(added(&hex(r#"{"error": "version", "text": "3.11"}"#)), Err(No::Version("3.11".into())));
        assert_eq!(added(&hex(r#"{"error": "computed"}"#)), Err(No::Computed));
        assert_eq!(added("NameError: x"), Err(No::Other("NameError: x".into())));
        let n = news(&hex(r#"[{"id": 1, "old": "0", "new": "1", "path": "a.py", "line": 7, "thread": null}, {"id": 2, "ended": true}, {"id": 3}]"#));
        let changed = News::Changed { id: 1, old: "0".into(), new: "1".into(), path: "a.py".into(), line: 7, thread: None };
        assert_eq!(n, [changed, News::Ended(2)]);
        assert!(news("None").is_empty() && news("").is_empty());
        let h = history_of(&hex(r#"{"total": 5, "files": ["a.py", "b.py"], "values": [[1, 3, "1.5"], [0, 4, "'x'"], [7, 1, "1"]]}"#)).unwrap();
        assert_eq!((h.total, h.values.len(), h.values[0].path.as_str(), h.values[0].line), (5, 2, "b.py", 3));
        assert_eq!(history_of(&hex("null")), None);
        let number = |v: &str| Recorded { value: v.into(), path: String::new(), line: 1 }.number();
        assert_eq!(["-2", "True", "Decimal('1.5')", "np.float64(2.5)", "'x'", "nan", "[1]", "(none)"].map(number), [Some(-2.), Some(1.), Some(1.5), Some(2.5), None, None, None, None]);
    }

    /// A stand-in for the debugger, and a program with the changes that have to be found.
    /// `ADD` is the module's expression.
    const PROGRAM: &str = r#"
import sys, types, json, threading
class Db:
    pydb_disposed = False
    is_files_filter_enabled = False
    def get_file_type(self, frame): return None if frame.f_code.co_filename == "prog" else 1
    def set_additional_thread_info(self, t): return types.SimpleNamespace()
    def set_suspend(self, t, why): pass
    def do_wait_suspend(self, t, frame, event, arg): out.extend(take())
db = Db()
sys.modules["pydevd"] = types.SimpleNamespace(get_global_debugger=lambda: db)
out = []
def take(): return json.loads(bytes.fromhex(sys.modules["_litebrisk_ide_changes"].take()))
def evaluate_expression(frame, expr): return eval(expr, frame.f_globals, frame.f_locals)
def watch(id, expr): return json.loads(bytes.fromhex(evaluate_expression(sys._getframe(1), f"{ADD}.add({id}, {json.dumps(expr)})")))
code = '''
class Box:
    size = 1
    @property
    def double(self): return 2
class Slot: __slots__ = ("x",)
def grow(a):
    a.append(3)
def make():
    a = 1
    return a
def main():
    n = 0
    items = [1, 2]
    box, slot, d = Box(), Slot(), {"ключ": 1}
    print([watch(i, e)["only"] for i, e in enumerate(["n", "items", "box.size", "slot.x", "d['ключ']"], 1)])
    print([watch(9, e)["error"] for e in ("box.double", "n + 1", "nope", "(1, 2)[0]")])
    n = make()
    n = 1
    grow(items)
    items = [1, 2, 3]
    box.size = 1
    box.size = 7
    slot.x = 5
    d["ключ"] = 2
    t = threading.Thread(target=d.clear); t.start(); t.join()
    del box.size
main()
'''
exec(compile(code, "prog", "exec"), {"watch": watch, "threading": threading})
print(json.dumps(out + take()))
"#;

    #[test]
    fn finds_the_line_of_a_change() {
        let python = if platform::fs::IGNORES_CASE { "python" } else { "python3" };
        let run = |code: &str| platform::process::command(python).args(["-X", "utf8", "-c", code]).output();
        if !run("import sys; sys.monitoring").is_ok_and(|o| o.status.success()) {
            return platform::skip_test("python 3.12", "finds_the_line_of_a_change");
        }
        let out = run(&format!("ADD = {}\n{PROGRAM}", literal(&module()))).unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[..2], ["[True, False, False, False, False]", "['computed', 'expression', 'missing', 'items']"]);
        let list: Vec<Value> = serde_json::from_str(lines[2]).unwrap();
        let told = |n: &Value| match n.get("ended") {
            Some(_) => format!("{} ended", n["id"]),
            None => format!("{} at {}: {} -> {}", n["id"], n["line"], n["old"].as_str().unwrap(), n["new"].as_str().unwrap()),
        };
        let expected = [
            "1 at 18: 0 -> 1",
            "2 at 8: [1, 2] -> [1, 2, 3]",
            "3 at 23: 1 -> 7",
            "4 at 24: (none) -> 5",
            "5 at 25: 1 -> 2",
            "5 at 26: 2 -> (none)",
            "3 at 27: 7 -> 1",
            "1 ended",
            "2 ended",
        ];
        assert_eq!(list.iter().map(told).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn records_the_values_of_a_loop() {
        let python = if platform::fs::IGNORES_CASE { "python" } else { "python3" };
        let run = |code: &str| platform::process::command(python).args(["-X", "utf8", "-c", code]).output();
        if !run("import sys; sys.monitoring").is_ok_and(|o| o.status.success()) {
            return platform::skip_test("python 3.12", "records_the_values_of_a_loop");
        }
        let (head, _) = PROGRAM.split_once("code = '''").unwrap();
        let program = format!(
            r#"ADD = {}
{head}
def record(id, expr): return json.loads(bytes.fromhex(evaluate_expression(sys._getframe(1), f"{{ADD}}.add({{id}}, {{json.dumps(expr)}}, True)")))
def history(id): return json.loads(bytes.fromhex(sys.modules["_litebrisk_ide_changes"].history(id)))
code = '''
class Box: pass
box = Box(); box.n = 0
def work():
    x = 0
    record(1, "x"); record(2, "box.n")
    for i in range(3000):
        x += 2
        if i % 1000 == 0:
            box.n = [i]
    return x
def main():
    work()
    box.n = "end"
main()
'''
exec(compile(code, "prog", "exec"), {{"record": record}})
for i in (1, 2):
    h = history(i); print(h["total"], len(h["values"]), h["values"][0], h["values"][-1])
print([n["id"] for n in out + take() if n.get("ended")], history(3))
"#,
            literal(&module())
        );
        let out = run(&program).unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8_lossy(&out.stdout);
        let expected = ["3001 1000 [0, 8, '4002'] [0, 8, '6000']", "5 5 [0, 6, '0'] [0, 14, \"'end'\"]", "[1, 2] None"];
        assert_eq!(text.lines().collect::<Vec<_>>(), expected);
    }
}
