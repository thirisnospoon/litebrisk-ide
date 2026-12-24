//! An error snapshot: the stack of a paused program with the source around its lines and the
//! variables of each function, limited in depth and size, as one JSON file to open later or on
//! another computer. It is data only: reading one runs nothing. What is secret is taken out
//! ([`Snapshot::hide`]) before anything is shown or written.

use crate::{parse_scopes, parse_variables, Client, Frame, Variable};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const EXTENSION: &str = "lbsnap";
const VERSION: u32 = 1;
/// A bigger file is not one of these.
pub const MAX_FILE: u64 = 32 << 20;

const FRAMES: usize = 40;
/// Variables of all functions, of one of them, and items of one value.
const VARIABLES: usize = 3000;
const OF_FRAME: usize = 600;
const ITEMS: usize = 50;
/// How deep values are followed below a function's variables.
const DEPTH: usize = 3;
/// Characters of one value.
const VALUE: usize = 1000;
/// Lines before and after the one that was running.
const AROUND: usize = 15;
const HIDDEN: &str = "•••";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    /// What was debugged, when (as text) and with which Python.
    pub program: String,
    pub made: String,
    pub python: String,
    /// `ValueError: no such order`.
    pub error: String,
    /// The innermost first.
    pub frames: Vec<SnapFrame>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SnapFrame {
    pub name: String,
    pub file: String,
    /// 0-based, as is `first`, the line `source` starts with.
    pub line: usize,
    pub first: usize,
    pub source: Vec<String>,
    pub variables: Vec<Var>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Var {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Var>,
    /// It holds more than `items`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

/// What must not leave the computer.
pub struct Hide<'a> {
    /// Whether a value with this name is a secret.
    pub name: &'a dyn Fn(&str) -> bool,
    /// A text without the secrets in it, and those secrets.
    pub text: &'a dyn Fn(&str) -> (String, Vec<String>),
    /// A path, or a text with paths, without the user's folders.
    pub paths: &'a dyn Fn(&str) -> String,
}

/// Groups debugpy adds to the variables of an object: its methods and what every class has.
fn is_group(v: &Variable) -> bool {
    v.type_name.is_empty() && v.name.ends_with(" variables")
}

/// The stack of the paused program. A function whose variables cannot be read has none.
pub async fn collect(client: &Client, frames: &[Frame], read: &(dyn Fn(&Path) -> Option<String> + Sync)) -> Vec<SnapFrame> {
    let mut left = VARIABLES;
    let mut out = Vec::new();
    for f in frames.iter().take(FRAMES) {
        let path = f.path.clone().unwrap_or_else(|| PathBuf::from("?"));
        let (first, source) = around(read(&path).as_deref().unwrap_or_default(), f.line);
        let variables = variables(client, f.id, left.min(OF_FRAME)).await;
        left -= variables.iter().map(count).sum::<usize>().min(left);
        out.push(SnapFrame { name: f.name.clone(), file: path.display().to_string(), line: f.line, first, source, variables });
    }
    out
}

fn around(text: &str, line: usize) -> (usize, Vec<String>) {
    let first = line.saturating_sub(AROUND);
    // A minified line is no source to read.
    (first, text.lines().skip(first).take(line - first + AROUND + 1).map(|l| l.chars().take(VALUE).collect()).collect())
}

fn count(v: &Var) -> usize {
    1 + v.items.iter().map(count).sum::<usize>()
}

/// The local variables of a function, level by level: when there are too many, the deep ones
/// are left out.
async fn variables(client: &Client, frame: i64, most: usize) -> Vec<Var> {
    let children = async |reference: i64| {
        let reply = client.request("variables", json!({"variablesReference": reference})).await;
        reply.ok().and_then(Result::ok).map(|v| parse_variables(&v)).unwrap_or_default()
    };
    let scopes = client.request("scopes", json!({"frameId": frame})).await.ok().and_then(Result::ok);
    let Some(locals) = scopes.and_then(|s| parse_scopes(&s).into_iter().next()) else { return Vec::new() };
    // Each with its place among them, its parent's, and what it holds.
    struct Node {
        var: Var,
        parent: Option<usize>,
        reference: i64,
        depth: usize,
    }
    let node = |v: Variable, parent, depth| Node {
        // Room for a secret to be recognized before the value is cut.
        var: Var { name: v.name, kind: v.type_name, value: v.value.chars().take(VALUE * 3).collect(), ..Default::default() },
        parent,
        reference: v.reference,
        depth,
    };
    let useful = |v: &Variable| !is_group(v) && v.type_name != "module" && v.name != "__exception__";
    let mut nodes: Vec<Node> = children(locals.reference).await.into_iter().filter(useful).take(most).map(|v| node(v, None, 0)).collect();
    let mut at = 0;
    while at < nodes.len() {
        let (reference, depth) = (nodes[at].reference, nodes[at].depth);
        // A class or a function as a value says enough by its name.
        if reference > 0 && !matches!(nodes[at].var.kind.as_str(), "type" | "function" | "method" | "builtin_function_or_method") {
            let room = most - nodes.len();
            if depth + 1 < DEPTH && room > 0 {
                let mut items: Vec<Variable> = children(reference).await.into_iter().filter(useful).collect();
                nodes[at].var.more = items.len() > ITEMS.min(room);
                items.truncate(ITEMS.min(room));
                nodes.extend(items.into_iter().map(|v| node(v, Some(at), depth + 1)));
            } else {
                nodes[at].var.more = true;
            }
        }
        at += 1;
    }
    let mut roots = Vec::new();
    // Children stand after their parents.
    while let Some(mut n) = nodes.pop() {
        n.var.items.reverse();
        match n.parent {
            Some(p) => nodes[p].var.items.push(n.var),
            None => roots.push(n.var),
        }
    }
    roots.reverse();
    roots
}

impl Snapshot {
    pub fn new(program: String, made: String, python: String, error: String, frames: Vec<SnapFrame>) -> Self {
        Self { version: VERSION, program, made, python, error, frames }
    }

    /// Takes the secrets out: values with a name that says so, what looks like one in any text,
    /// and each of these wherever else it stands.
    pub fn hide(&mut self, hide: &Hide) {
        let mut found = BTreeSet::new();
        let mut text = |t: &mut String| {
            let (clean, secrets) = (hide.text)(t);
            found.extend(secrets);
            *t = (hide.paths)(&clean);
        };
        for t in [&mut self.program, &mut self.error] {
            text(t);
        }
        for f in &mut self.frames {
            text(&mut f.file);
            hide_keys(&mut f.source);
            f.source.iter_mut().for_each(&mut text);
        }
        for f in &mut self.frames {
            hide_all(&mut f.variables, hide, &mut found);
        }
        // Too short a secret would take pieces of other words with it.
        let mut found: Vec<String> = found.into_iter().map(|s| s.trim_matches(['\'', '"']).to_string()).filter(|s| s.chars().count() >= 5).collect();
        found.sort_by_key(|s| std::cmp::Reverse(s.len()));
        self.each_text(&mut |t| {
            for s in found.iter().filter(|s| !s.chars().all(|c| c == '•')) {
                if t.contains(s.as_str()) {
                    *t = t.replace(s.as_str(), HIDDEN);
                }
            }
        });
        self.frames.iter_mut().for_each(|f| f.variables.iter_mut().for_each(cut));
    }

    fn each_text(&mut self, f: &mut dyn FnMut(&mut String)) {
        fn of_var(v: &mut Var, f: &mut dyn FnMut(&mut String)) {
            f(&mut v.name);
            f(&mut v.value);
            v.items.iter_mut().for_each(|i| of_var(i, f));
        }
        f(&mut self.program);
        f(&mut self.error);
        for frame in &mut self.frames {
            f(&mut frame.file);
            frame.source.iter_mut().for_each(&mut *f);
            frame.variables.iter_mut().for_each(|v| of_var(v, f));
        }
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    /// A file that is not a snapshot, or one of a newer version, says so. The depth is limited
    /// by the JSON reader.
    pub fn parse(json: &str) -> Result<Snapshot, Unreadable> {
        let s: Snapshot = serde_json::from_str(json).map_err(|_| Unreadable::NotOne)?;
        if s.version > VERSION { Err(Unreadable::Newer) } else { Ok(s) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    NotOne,
    Newer,
}

fn hide_all(vars: &mut [Var], hide: &Hide, found: &mut BTreeSet<String>) {
    let mut before_is_name = false;
    for v in vars {
        if v.kind != "NoneType" && before_is_name || v.kind != "NoneType" && (hide.name)(v.name.trim_matches(['\'', '"'])) {
            take(v, found);
            before_is_name = false;
            continue;
        }
        // `("password", "…")`: the next item is what this one names.
        before_is_name = v.value.starts_with(['\'', '"']) && (hide.name)(v.value.trim_matches(['\'', '"']));
        for t in [&mut v.name, &mut v.value] {
            let (clean, secrets) = (hide.text)(t);
            found.extend(secrets);
            *t = (hide.paths)(&clean);
        }
        hide_all(&mut v.items, hide, found);
    }
}

/// The lines of a private key, also of one that begins above or ends below the shown source.
fn hide_keys(source: &mut [String]) {
    let edge = |l: &String, which: &str| l.contains(which) && l.contains("PRIVATE KEY-----");
    let mut inside = source.iter().find(|l| edge(l, "-----BEGIN") || edge(l, "-----END")).is_some_and(|l| !edge(l, "-----BEGIN"));
    for l in source {
        inside |= edge(l, "-----BEGIN");
        let last = edge(l, "-----END");
        if inside {
            *l = HIDDEN.into();
        }
        inside &= !last;
    }
}

/// A secret, with all that it holds.
fn take(v: &mut Var, found: &mut BTreeSet<String>) {
    // `None`, `True` and numbers of a few digits are no secrets to look for elsewhere.
    if v.items.is_empty() && v.kind == "str" {
        found.insert(std::mem::take(&mut v.value));
    }
    v.items.iter_mut().for_each(|i| take(i, found));
    (v.value, v.items, v.more) = (HIDDEN.into(), Vec::new(), false);
}

fn cut(v: &mut Var) {
    if let Some((at, _)) = v.value.char_indices().nth(VALUE) {
        v.value.truncate(at);
        v.value.push('…');
    }
    v.items.iter_mut().for_each(cut);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(name: &str, kind: &str, value: &str, items: Vec<Var>) -> Var {
        Var { name: name.into(), kind: kind.into(), value: value.into(), items, more: false }
    }

    fn snapshot() -> Snapshot {
        let user = var("user", "dict", "{'password': 'hunter22', 'age': 5}", vec![var("'password'", "str", "'hunter22'", vec![]), var("'age'", "int", "5", vec![])]);
        let pair = var("pair", "tuple", "('password', 'swordfish')", vec![var("0", "str", "'password'", vec![]), var("1", "str", "'swordfish'", vec![])]);
        let frame = SnapFrame {
            name: "login".into(),
            file: "/home/ann/app/a.py".into(),
            line: 1,
            first: 0,
            source: vec!["def login():".into(), "    check('hunter22')".into()],
            variables: vec![user, pair, var("again", "str", "'is hunter22 right'", vec![]), var("password", "NoneType", "None", vec![]), var("long", "str", &"ї".repeat(2000), vec![])],
        };
        Snapshot::new("app".into(), "2026".into(), "3.14".into(), "ValueError: bad hunter22 /home/ann/app".into(), vec![frame])
    }

    #[test]
    fn secrets_are_taken_out_wherever_they_stand() {
        let mut s = snapshot();
        s.hide(&Hide { name: &|n| n == "password", text: &|t| (t.to_string(), Vec::new()), paths: &|t| t.replace("/home/ann/app", "").trim_start_matches('/').to_string() });
        let json = s.to_json().unwrap();
        assert!(!json.contains("hunter22") && !json.contains("swordfish") && !json.contains("ann"), "{json}");
        assert_eq!(s.error, "ValueError: bad ••• ");
        let f = &s.frames[0];
        assert_eq!((f.file.as_str(), f.source[1].as_str()), ("a.py", "    check('•••')"));
        assert_eq!(f.variables[0].items[1].value, "5");
        assert_eq!(f.variables[1].items.iter().map(|v| v.value.as_str()).collect::<Vec<_>>(), ["'password'", "•••"]);
        assert_eq!(f.variables[4].value.chars().count(), VALUE + 1);
        assert_eq!(Snapshot::parse(&json), Ok(s));
    }

    #[test]
    fn keys_in_the_source() {
        let hidden = |s: &[&str]| {
            let mut v: Vec<String> = s.iter().map(|l| l.to_string()).collect();
            hide_keys(&mut v);
            v.iter().map(|l| if l == HIDDEN { '•' } else { '.' }).collect::<String>()
        };
        let (begin, end) = ("k = -----BEGIN RSA PRIVATE KEY-----", "-----END RSA PRIVATE KEY----- x");
        assert_eq!(hidden(&["a", begin, "MIIE", end, "b"]), ".•••.");
        assert_eq!(hidden(&["MIIE", end, "b", begin, "x"]), "••.••");
        assert_eq!(hidden(&["a", "b"]), "..");
    }

    #[test]
    fn other_files_are_refused() {
        assert_eq!(Snapshot::parse("{}"), Err(Unreadable::NotOne));
        assert_eq!(Snapshot::parse("\u{0}"), Err(Unreadable::NotOne));
        let deep = format!("{}{}", r#"{"version":1,"items":"#, "[".repeat(100_000));
        assert_eq!(Snapshot::parse(&deep), Err(Unreadable::NotOne));
        let newer = snapshot().to_json().unwrap().replace("\"version\": 1", "\"version\": 9");
        assert_eq!(Snapshot::parse(&newer), Err(Unreadable::Newer));
    }

    #[test]
    fn source_around_a_line() {
        let text: String = (0..100).map(|i| format!("l{i}\n")).collect();
        let (first, lines) = around(&text, 50);
        assert_eq!((first, lines.len(), lines[50 - first].as_str()), (35, 31, "l50"));
        assert_eq!(around(&text, 2).0, 0);
        assert_eq!(around("", 7).1, [""; 0]);
        // The file is shorter by now.
        assert_eq!(around("a\nb", 70).1, [""; 0]);
    }
}
