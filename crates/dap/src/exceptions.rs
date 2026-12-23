//! Exception breakpoints: the class list and the setExceptionBreakpoints arguments.

use crate::values::decode_hex_repr;
use serde_json::{json, Value};

/// A Python exception breakpoint for a class: `ValueError`, `mypkg.MyError`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExcClass {
    pub name: String,
    /// Stop where it is raised, even if handled.
    pub raised: bool,
    /// Stop when nothing handles it.
    pub uncaught: bool,
    /// Raised in a library: no stop there (one that nothing handles still stops).
    pub ignore_libraries: bool,
    pub enabled: bool,
}

/// A new row: stops where raised and when uncaught.
impl Default for ExcClass {
    fn default() -> Self {
        Self { name: String::new(), raised: true, uncaught: true, ignore_libraries: false, enabled: true }
    }
}

/// setExceptionBreakpoints arguments. With class breakpoints everything goes as
/// exceptionOptions (debugpy then ignores `filters`); "Python Exceptions" alone means all.
pub fn exception_args(muted: bool, raised: bool, uncaught: bool, classes: &[ExcClass]) -> Value {
    if muted {
        return json!({"filters": []});
    }
    let mut filters = Vec::new();
    if raised {
        filters.push("raised");
    }
    if uncaught {
        filters.push("uncaught");
    }
    let classes: Vec<&ExcClass> = classes.iter().filter(|c| c.enabled && !c.name.trim().is_empty() && (c.raised || c.uncaught)).collect();
    if classes.is_empty() {
        return json!({"filters": filters});
    }
    let all = json!({"names": ["Python Exceptions"]});
    let mut opts = Vec::new();
    let mut add = |path: Value, raised: bool, uncaught: bool| {
        for mode in [raised.then_some("always"), uncaught.then_some("unhandled")].into_iter().flatten() {
            opts.push(json!({"path": path, "breakMode": mode}));
        }
    };
    add(json!([all]), raised, uncaught);
    for c in classes {
        add(json!([all, {"names": [c.name.trim()]}]), c.raised, c.uncaught);
    }
    json!({"filters": filters, "exceptionOptions": opts})
}

/// Where the exception that stopped the program was raised.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raised {
    /// The file of the innermost frame of its traceback, which debugpy does not report when it
    /// is in a library.
    pub file: String,
    /// The names of its class and of the classes above it.
    pub classes: Vec<String>,
}

/// For the frame that is stopped on an exception; the reply is for [`raised`].
pub const RAISED: &str = "(lambda e, j: (lambda t: ([t.append(t[-1].tb_next) for _ in iter(lambda: t[-1].tb_next, None)], \
    j.dumps([t[-1].tb_frame.f_code.co_filename, [c.__name__ for c in e[0].__mro__]]).encode().hex())[1])([e[2]]))\
    (__exception__, __import__('json'))";

pub fn raised(reply: &str) -> Option<Raised> {
    let (file, classes) = serde_json::from_str(&decode_hex_repr(reply)?).ok()?;
    Some(Raised { file, classes })
}

/// Whether to stop on an exception a library raised. `all`: "On raised exceptions" is on, and
/// whether it ignores libraries.
pub fn stops_in_libraries(all: Option<bool>, classes: &[ExcClass], raised: &Raised) -> bool {
    // A class can be named by another module than its own.
    let named = |c: &ExcClass| raised.classes.iter().any(|r| c.name.trim().rsplit('.').next() == Some(r));
    all == Some(false) || classes.iter().any(|c| c.enabled && c.raised && !c.ignore_libraries && named(c))
}

/// setExceptionBreakpoints arguments that find where a run or a test fails: what nothing
/// handles, and what leaves the user's code into a library (a test framework catches it).
/// Exceptions the program handles itself do not stop it.
pub fn failure_args() -> Value {
    json!({"filters": ["uncaught", "userUnhandled"]})
}

/// The class in debugpy's `typeName`, and whether the program is stopped where the exception
/// ends it: then debugpy adds "(note: full exception trace is shown but execution is paused
/// at: <module>)" to the name.
pub fn exception_name(type_name: &str) -> (&str, bool) {
    match type_name.split_once("(note:") {
        Some((name, note)) => (name.trim(), note.contains("paused at: <module>")),
        None => (type_name.trim(), false),
    }
}

/// Whether a stop on the exception `name` is the failure looked for: the class the output of
/// the failed run named (with its module there, perhaps without it here), or anything that
/// ends the program (`ends`), which may fail in another way this time.
pub fn is_failure(expected: Option<&str>, name: &str, ends: bool) -> bool {
    let class = |s: &str| s.rsplit('.').next().unwrap_or(s).to_string();
    ends || expected.is_none_or(|e| class(e) == class(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn failures() {
        let noted = "MyErr       (note: full exception trace is shown but execution is paused at: <module>)";
        assert_eq!(exception_name(noted), ("MyErr", true));
        assert_eq!(exception_name("shop.errors.OutOfStock"), ("shop.errors.OutOfStock", false));
        assert_eq!(exception_name("KeyError (note: full exception trace is shown but execution is paused at: load)"), ("KeyError", false));
        assert!(is_failure(Some("shop.errors.OutOfStock"), "OutOfStock", false));
        assert!(is_failure(Some("ValueError"), "ValueError", false));
        assert!(!is_failure(Some("ValueError"), "StopIteration", false));
        // Another end of the program, or an unknown one.
        assert!(is_failure(Some("ValueError"), "SystemExit", true));
        assert!(is_failure(None, "KeyError", false));
    }

    #[test]
    fn exception_breakpoint_args() {
        let c = |n: &str, raised: bool| ExcClass { name: n.into(), raised, ..Default::default() };
        assert_eq!(exception_args(false, false, true, &[]), json!({"filters": ["uncaught"]}));
        assert_eq!(exception_args(true, true, true, &[c("ValueError", true)]), json!({"filters": []}));
        let v = exception_args(false, false, true, &[c("ValueError", true), c("KeyError", false), c("", true)]);
        let opts = v["exceptionOptions"].as_array().unwrap();
        assert_eq!(opts.len(), 4);
        assert_eq!(opts[0], json!({"path": [{"names": ["Python Exceptions"]}], "breakMode": "unhandled"}));
        assert_eq!(opts[1], json!({"path": [{"names": ["Python Exceptions"]}, {"names": ["ValueError"]}], "breakMode": "always"}));
        assert_eq!((&opts[2]["breakMode"], &opts[2]["path"][1]["names"][0]), (&json!("unhandled"), &json!("ValueError")));
        assert_eq!((&opts[3]["breakMode"], &opts[3]["path"][1]["names"][0]), (&json!("unhandled"), &json!("KeyError")));
        // Nothing for all exceptions: only the classes.
        let v = exception_args(false, false, false, &[ExcClass { enabled: false, ..c("A", true) }, c("B", true)]);
        assert_eq!(v["exceptionOptions"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn libraries_are_ignored_where_asked() {
        let hex: String = br#"["C:\\lib\\json.py", ["JSONDecodeError", "ValueError", "Exception"]]"#.iter().map(|b| format!("{b:02x}")).collect();
        let r = raised(&format!("'{hex}'")).unwrap();
        assert_eq!(r.file, "C:\\lib\\json.py");
        assert_eq!(raised("NameError: __exception__"), None);
        let c = |n: &str, ignore_libraries: bool| ExcClass { name: n.into(), ignore_libraries, ..Default::default() };
        assert!(stops_in_libraries(Some(false), &[], &r));
        assert!(!stops_in_libraries(Some(true), &[], &r));
        assert!(!stops_in_libraries(Some(true), &[c("ValueError", true), c("KeyError", false)], &r));
        assert!(stops_in_libraries(Some(true), &[c("json.JSONDecodeError", false)], &r));
        assert!(!stops_in_libraries(None, &[ExcClass { enabled: false, ..c("ValueError", false) }], &r));
    }
}
