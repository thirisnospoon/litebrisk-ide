//! Values shown beside the code: the Python that evaluates a line and cuts its value short
//! (`inline_value.py`), and its answer.

use serde_json::Value as Json;

/// Defines `evaluate(code, ns, name, line)`; runs in the Python Console and in a kernel.
pub const HELPER: &str = include_str!("inline_value.py");

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The value on one line, and as much of it as is worth reading. `printed`: what the code
    /// printed, as it has no value of its own.
    Value { text: String, full: String, printed: bool },
    /// The code ran and has no value (`import os`, `del x`).
    None,
    /// A line that has none to ask for (`else:`, a comment).
    Nothing,
    /// The exception's last line, and its traceback.
    Error { text: String, full: String },
}

impl Answer {
    pub fn parse(v: &Json) -> Answer {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        match v["kind"].as_str() {
            Some("value") => Answer::Value { text: s("text"), full: s("full"), printed: v["printed"] == true },
            Some("error") => Answer::Error { text: s("text"), full: s("full") },
            Some("none") => Answer::None,
            _ => Answer::Nothing,
        }
    }
}
