//! Where code reads environment variables: `os.getenv("X")`, `os.environ["X"]`,
//! `os.environ.get("X")`, python-decouple's `config("X")`, and `process.env.X` in JavaScript
//! and TypeScript.

use crate::signature::imports;
use crate::Lang;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// A variable's name in the code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvUse {
    pub name: String,
    /// The name itself, without quotes.
    pub range: Range<usize>,
    /// The code reads it and gives no value for when it is missing.
    pub needed: bool,
}

/// How the module calls what it took from `os` and `decouple`.
#[derive(Clone, Copy, Default)]
struct Names {
    environ: bool,
    getenv: bool,
    config: bool,
}

fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

fn script(lang: Lang) -> bool {
    matches!(lang, Lang::JavaScript | Lang::TypeScript | Lang::Tsx)
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && !s.as_bytes()[0].is_ascii_digit()
}

/// Whether the text can read the environment at all: a cheap look before parsing it.
pub fn may_read_env(lang: Lang, text: &str) -> bool {
    match lang {
        Lang::Python => ["environ", "getenv", "decouple"].iter().any(|w| text.contains(w)),
        l => script(l) && text.contains("process.env"),
    }
}

/// Every environment variable the code names, in no particular order.
pub fn env_uses(lang: Lang, tree: &Tree, text: &str) -> Vec<EnvUse> {
    let mut out = Vec::new();
    if !may_read_env(lang, text) {
        return out;
    }
    let mut names = Names::default();
    if lang == Lang::Python {
        for i in imports(tree, text) {
            let has = |module: &str, name: &str| i.from.as_deref() == Some(module) && i.names.iter().any(|(bound, what)| bound == name && what == name);
            names.environ |= has("os", "environ");
            names.getenv |= has("os", "getenv");
            names.config |= has("decouple", "config");
        }
    }
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        out.extend(if lang == Lang::Python { python_use(n, text, names) } else { script_use(n, text) });
        let mut w = n.walk();
        stack.extend(n.named_children(&mut w));
    }
    out
}

/// The text of a plain string (`"X"`) and where it is, without the quotes.
fn plain_string(n: Node, text: &str) -> Option<(String, Range<usize>)> {
    if n.kind() != "string" {
        return None;
    }
    let s = src(n, text);
    let inner = s.strip_prefix(['"', '\'']).and_then(|r| r.strip_suffix(['"', '\'']))?;
    is_name(inner).then(|| (inner.to_string(), n.start_byte() + 1..n.end_byte() - 1))
}

/// Whether `n` is the left operand of one of `operators`, or is assigned to: it needs no value.
fn has_fallback(n: Node, text: &str, operators: &[&str]) -> bool {
    let Some(p) = n.parent() else { return false };
    let left = p.child_by_field_name("left").is_some_and(|l| l.id() == n.id());
    match p.kind() {
        "parenthesized_expression" => has_fallback(p, text, operators),
        "assignment" | "assignment_expression" => left,
        "delete_statement" => true,
        "boolean_operator" | "binary_expression" | "augmented_assignment_expression" => {
            left && p.child_by_field_name("operator").is_some_and(|o| operators.contains(&src(o, text)))
        }
        _ => false,
    }
}

fn python_use(n: Node, text: &str, names: Names) -> Option<EnvUse> {
    let environ = |s: &str| s == "os.environ" || (names.environ && s == "environ");
    match n.kind() {
        "call" => {
            let f = src(n.child_by_field_name("function")?, text);
            let config = names.config && f == "config";
            let reads = config || f == "os.getenv" || (names.getenv && f == "getenv") || f.strip_suffix(".get").is_some_and(environ);
            let other = f.strip_suffix(".setdefault").or_else(|| f.strip_suffix(".pop")).is_some_and(environ);
            if !reads && !other {
                return None;
            }
            let args = n.child_by_field_name("arguments")?;
            let mut w = args.walk();
            let args: Vec<Node> = args.named_children(&mut w).filter(|a| a.kind() != "comment").collect();
            let (name, range) = plain_string(*args.first()?, text)?;
            let default = args[1..].iter().any(|a| match a.kind() {
                "keyword_argument" => a.child_by_field_name("name").is_some_and(|k| src(k, text) == "default"),
                _ => true,
            });
            Some(EnvUse { name, range, needed: reads && !default && !has_fallback(n, text, &["or"]) })
        }
        "subscript" if environ(src(n.child_by_field_name("value")?, text)) => {
            let (name, range) = plain_string(n.child_by_field_name("subscript")?, text)?;
            Some(EnvUse { name, range, needed: !has_fallback(n, text, &[]) })
        }
        _ => None,
    }
}

fn script_use(n: Node, text: &str) -> Option<EnvUse> {
    if !matches!(n.kind(), "member_expression" | "subscript_expression") || src(n.child_by_field_name("object")?, text) != "process.env" {
        return None;
    }
    let (name, range) = match n.child_by_field_name("property") {
        Some(p) => (src(p, text).to_string(), p.byte_range()),
        None => plain_string(n.child_by_field_name("index")?, text)?,
    };
    // `process.env.X!` is TypeScript's "it is there", not a value.
    let fallback = has_fallback(n, text, &["||", "??", "||=", "??="]);
    is_name(&name).then_some(EnvUse { name, range, needed: !fallback })
}

/// Where the variable's name typed so far starts, when `before` (the line up to the caret)
/// ends inside one. `config("` counts in a file that uses python-decouple, which `decouple`
/// tells (it may have to read the whole file, so it is asked last).
pub fn env_prefix(lang: Lang, before: &str, decouple: impl FnOnce() -> bool) -> Option<usize> {
    let start = before.len() - before.bytes().rev().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
    let head = &before[..start];
    if script(lang) && head.ends_with("process.env.") {
        return Some(start);
    }
    let head = head.strip_suffix(['"', '\''])?.trim_end();
    let ends = |what: &str| head.strip_suffix(what).is_some_and(|b| !b.ends_with(|c: char| c.is_alphanumeric() || c == '_'));
    let found = match lang {
        Lang::Python => {
            let open = |f: &str| ends(&format!("{f}(")) || ends(&format!("os.{f}("));
            open("getenv")
                || ["get", "setdefault", "pop"].iter().any(|m| open(&format!("environ.{m}")))
                || ends("environ[")
                || ends("os.environ[")
                || (ends("config(") && decouple())
        }
        l => script(l) && ends("process.env["),
    };
    found.then_some(start)
}

/// Variables that systems, shells, Python, Node and CI services set themselves.
pub fn is_system_variable(name: &str) -> bool {
    const NAMES: &[&str] = &[
        "ALLUSERSPROFILE", "APPDATA", "CI", "COLORTERM", "COMPUTERNAME", "COMSPEC", "CONDA_DEFAULT_ENV", "CONDA_PREFIX", "DISPLAY", "EDITOR", "GITHUB_ACTIONS",
        "GITLAB_CI", "HOME", "HOMEDRIVE", "HOMEPATH", "HOSTNAME", "LANG", "LANGUAGE", "LOCALAPPDATA", "LOGNAME", "NODE_ENV", "NO_COLOR",
        "NUMBER_OF_PROCESSORS", "OS", "PATH", "PATHEXT", "PROCESSOR_ARCHITECTURE", "PROGRAMDATA", "PROGRAMFILES", "PUBLIC", "PWD", "PYTEST_CURRENT_TEST",
        "SHELL", "SSH_AUTH_SOCK", "SYSTEMDRIVE", "SYSTEMROOT", "TEMP", "TERM", "TMP", "TMPDIR", "TZ", "USER", "USERDOMAIN", "USERNAME", "USERPROFILE",
        "VIRTUAL_ENV", "WAYLAND_DISPLAY", "WINDIR",
    ];
    let upper = name.to_ascii_uppercase();
    NAMES.contains(&upper.as_str()) || ["LC_", "PYTHON", "XDG_", "npm_"].iter().any(|p| name.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uses(lang: Lang, text: &str) -> Vec<(String, bool)> {
        let mut u = env_uses(lang, &crate::parse_full(lang, text, None).unwrap(), text);
        u.sort_by_key(|u| u.range.start);
        assert!(u.iter().all(|u| text[u.range.clone()] == u.name));
        u.into_iter().map(|u| (u.name, u.needed)).collect()
    }

    fn list(v: &[(&str, bool)]) -> Vec<(String, bool)> {
        v.iter().map(|(n, b)| (n.to_string(), *b)).collect()
    }

    #[test]
    fn python_reads() {
        let t = "import os\nfrom os import environ\nfrom decouple import config\n\
            a = os.getenv('A')\nb = os.getenv(\"B\", 'x')\nc = os.environ['C']\nd = os.environ.get('D') or 1\ne = environ['E']\n\
            os.environ['F'] = '1'\ndel os.environ['G']\nh = config('H', cast=int)\ni = config('I', default=1)\nj = (os.getenv('J')) or ''\n\
            k = os.getenv(name)\nl = os.getenv(f'{x}')\nm = getenv('M')\nn = other.environ['N']\no = 1 or os.getenv('O')\nos.environ.setdefault('P', '1')\n";
        assert_eq!(
            uses(Lang::Python, t),
            list(&[("A", true), ("B", false), ("C", true), ("D", false), ("E", true), ("F", false), ("G", false), ("H", true), ("I", false), ("J", false), ("O", true), ("P", false)])
        );
        assert!(uses(Lang::Python, "import os\nx = config('A')\ny = environ['B']\n").is_empty());
    }

    #[test]
    fn script_reads() {
        let t = "const a = process.env.A;\nconst b = process.env.B ?? 'x';\nconst c = process.env['C'] || 1;\nprocess.env.D = '1';\nconst e = process.env[\"E\"];\nx.env.F;\nprocess.env.G ||= 'x';\n";
        assert_eq!(uses(Lang::JavaScript, t), list(&[("A", true), ("B", false), ("C", false), ("D", false), ("E", true), ("G", false)]));
        assert_eq!(uses(Lang::TypeScript, "const a: string = process.env.A!;\n"), list(&[("A", true)]));
    }

    #[test]
    fn where_a_name_is_typed() {
        let py = |b: &str| env_prefix(Lang::Python, b, || true).map(|i| &b[i..] == b.rsplit(['"', '\'']).next().unwrap());
        for b in ["x = os.getenv(\"", "os.getenv('DB_", "os.environ[\"A", "os.environ.get( 'A", "environ['", "getenv(\"", "config(\"X", "f(os.environ.pop('"] {
            assert_eq!(py(b), Some(true), "{b}");
        }
        for b in ["x = \"", "os.getenv(", "my_config('", "os.getenv('A', '", "os.environ['A'", "print('os.getenv(A"] {
            assert_eq!(py(b), None, "{b}");
        }
        assert_eq!(env_prefix(Lang::Python, "config('", || false), None);
        assert_eq!(env_prefix(Lang::Tsx, "f(process.env.DB", || false), Some(14));
        assert_eq!(env_prefix(Lang::JavaScript, "process.env['", || false), Some(13));
        assert_eq!(env_prefix(Lang::Python, "process.env.", || true), None);
    }
}
