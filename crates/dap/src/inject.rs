//! Python modules of Litebrisk IDE in a paused program: put there by evaluating an expression,
//! under a name no `import` finds, and called the same way.

use serde_json::Value;

/// The module `code` as an expression; it is put into the program the first time.
pub fn module(name: &str, code: &str) -> String {
    let (name, code) = (literal(name), literal(code));
    format!(
        "(lambda s, b: s.modules.get({name}) or (lambda m: (b.exec({code}, m.__dict__), s.modules.__setitem__(m.__name__, m), m)[2])\
         (b.type(s)({name})))(__import__('sys'), __import__('builtins'))"
    )
}

/// The module where it is in the program already, else nothing is done.
pub fn call(name: &str, what: &str) -> String {
    format!("(lambda m: m and m.{what})(__import__('sys').modules.get({}))", literal(name))
}

/// A JSON string is a valid Python literal.
pub fn literal(s: &str) -> String {
    Value::from(s).to_string()
}
