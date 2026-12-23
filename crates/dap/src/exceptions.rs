//! Exception breakpoints: the class list and the setExceptionBreakpoints arguments.

use serde_json::{json, Value};

/// A Python exception breakpoint for a class: `ValueError`, `mypkg.MyError`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExcClass {
    pub name: String,
    /// Stop where it is raised, even if handled.
    pub raised: bool,
    /// Stop when nothing handles it.
    pub uncaught: bool,
    pub enabled: bool,
}

/// A new row: stops where raised and when uncaught.
impl Default for ExcClass {
    fn default() -> Self {
        Self { name: String::new(), raised: true, uncaught: true, enabled: true }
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
    // Raised covers uncaught: the raise happens first.
    if raised {
        opts.push(json!({"path": [all], "breakMode": "always"}));
    } else if uncaught {
        opts.push(json!({"path": [all], "breakMode": "unhandled"}));
    }
    for c in classes {
        let mode = if c.raised { "always" } else { "unhandled" };
        opts.push(json!({"path": [all, {"names": [c.name.trim()]}], "breakMode": mode}));
    }
    json!({"filters": filters, "exceptionOptions": opts})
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
        let c = |n: &str, raised: bool| ExcClass { name: n.into(), raised, uncaught: true, enabled: true };
        assert_eq!(exception_args(false, false, true, &[]), json!({"filters": ["uncaught"]}));
        assert_eq!(exception_args(true, true, true, &[c("ValueError", true)]), json!({"filters": []}));
        let v = exception_args(false, false, true, &[c("ValueError", true), c("KeyError", false), c("", true)]);
        let opts = v["exceptionOptions"].as_array().unwrap();
        assert_eq!(opts.len(), 3);
        assert_eq!(opts[0], json!({"path": [{"names": ["Python Exceptions"]}], "breakMode": "unhandled"}));
        assert_eq!(opts[1], json!({"path": [{"names": ["Python Exceptions"]}, {"names": ["ValueError"]}], "breakMode": "always"}));
        assert_eq!(opts[2]["breakMode"], "unhandled");
        // Nothing for all exceptions: only the classes.
        let v = exception_args(false, false, false, &[ExcClass { enabled: false, ..c("A", true) }, c("B", true)]);
        assert_eq!(v["exceptionOptions"].as_array().unwrap().len(), 1);
    }
}
