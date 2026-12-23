//! A value of a program as Python code that makes an equal one (`as_code.py` writes it in the
//! program), with the imports it needs and the places left for what has no code.

use serde::Deserialize;
use std::collections::BTreeMap;

/// The Python side: `answer(value)` replies with the hex of what [`parse`] reads.
pub const MODULE: &str = include_str!("as_code.py");
pub const NAME: &str = "_litebrisk_ide_as_code";

/// `from module import name as used`; without a name the module itself.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub struct Import(pub String, pub String, pub String);

/// A place in the code that a person has to fill in.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Todo {
    /// What stands there: a name that does not exist, so that the code cannot run as it is.
    pub name: String,
    pub kind: String,
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Written {
    pub code: String,
    pub imports: Vec<Import>,
    pub todo: Vec<Todo>,
}

pub fn parse(json: &str) -> Option<Written> {
    serde_json::from_str(json).ok()
}

/// Import lines in the usual order, the names of one module together.
pub fn import_lines(imports: &[Import]) -> Vec<String> {
    let mut sorted = imports.to_vec();
    sorted.sort();
    sorted.dedup();
    let mut out = Vec::new();
    let mut from: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let named = |name: &str, used: &str| if name == used { name.to_string() } else { format!("{name} as {used}") };
    for Import(module, name, used) in &sorted {
        match name.as_str() {
            "" => out.push(format!("import {}", named(module, used))),
            _ => from.entry(module).or_default().push(named(name, used)),
        }
    }
    out.extend(from.into_iter().map(|(m, names)| format!("from {m} import {}", names.join(", "))));
    out
}

/// A comment for each place left open.
pub fn todo_lines(todo: &[Todo]) -> Vec<String> {
    todo.iter().map(|t| format!("# {}: a value of type {} stood here; {}", t.name, t.kind, t.why)).collect()
}

impl Written {
    /// The code, below its imports and the comments on what is missing.
    pub fn text(&self) -> String {
        let mut blocks = vec![import_lines(&self.imports).join("\n"), todo_lines(&self.todo).join("\n"), self.code.clone()];
        blocks.retain(|b| !b.is_empty());
        blocks.join("\n\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn i(module: &str, name: &str, used: &str) -> Import {
        Import(module.into(), name.into(), used.into())
    }

    #[test]
    fn text_with_imports_and_places() {
        let w = parse(r#"{"code": "Order(at=datetime(2024, 1, 2), who=TODO_1)", "imports": [["shop.models", "Order", "Order"], ["datetime", "datetime", "datetime"]], "todo": [["TODO_1", "socket.socket", "it is open"]]}"#).unwrap();
        assert_eq!(
            w.text(),
            "from datetime import datetime\nfrom shop.models import Order\n\n# TODO_1: a value of type socket.socket stood here; it is open\n\nOrder(at=datetime(2024, 1, 2), who=TODO_1)"
        );
        assert_eq!(Written { code: "[1]".into(), ..Default::default() }.text(), "[1]");
        let lines = import_lines(&[i("a", "X", "X"), i("numpy", "", "np"), i("a", "B", "B_2"), i("re", "", "re"), i("a", "X", "X")]);
        assert_eq!(lines, ["import numpy as np", "import re", "from a import B as B_2, X"]);
        assert_eq!(parse("NameError"), None);
    }

    /// What the module writes, evaluated again, gives the values it was made from.
    #[test]
    fn code_makes_equal_values() {
        let python = if platform::fs::IGNORES_CASE { "python" } else { "python3" };
        if !platform::process::command(python).arg("--version").output().is_ok_and(|o| o.status.success()) {
            return platform::skip_test("python", "code_makes_equal_values");
        }
        let program = format!("W = {{}}\nexec({}, W)\n{}", serde_json::Value::from(MODULE), include_str!("as_code_check.py"));
        let out = platform::process::command(python).args(["-X", "utf8", "-c", &program]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
    }
}
