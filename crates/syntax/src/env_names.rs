//! Where code reads environment variables: `os.getenv("X")`, `os.environ["X"]`,
//! `os.environ.get("X")`, python-decouple's `config("X")`, django-environ's `env("X")`, the
//! fields of pydantic-settings, `process.env.X` and `import.meta.env.X` in JavaScript and
//! TypeScript, and `${X}` in Compose files.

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
    /// The name is made from a field of a settings class: what is before the field's own name.
    /// `range` is the field then, and `name` is in capitals: the case does not count there.
    pub field: Option<String>,
}

impl EnvUse {
    fn new(name: String, range: Range<usize>, needed: bool) -> EnvUse {
        EnvUse { name, range, needed, field: None }
    }

    pub fn is(&self, name: &str) -> bool {
        if self.field.is_some() {
            self.name.eq_ignore_ascii_case(name)
        } else {
            self.name == name
        }
    }
}

/// How the module calls what it took from `os` and `decouple`, and its objects of
/// django-environ's or environs' `Env`.
#[derive(Default)]
struct Names {
    environ: bool,
    getenv: bool,
    config: bool,
    envs: Vec<String>,
}

/// The methods of an `Env` that read a variable.
const ENV_METHODS: &[&str] = &[
    "bool", "bytes", "cache", "cache_url", "channels", "date", "datetime", "db", "db_url", "decimal", "dict", "email", "email_url", "enum", "float", "get_value",
    "int", "json", "list", "log_level", "path", "search_url", "str", "timedelta", "tuple", "unicode", "url", "uuid",
];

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
        Lang::Python => ["environ", "getenv", "decouple", "BaseSettings"].iter().any(|w| text.contains(w)),
        l => script(l) && (text.contains("process.env") || text.contains("import.meta.env")),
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
    if lang == Lang::Python && text.contains("Env(") {
        let mut stack = vec![tree.root_node()];
        while let Some(n) = stack.pop() {
            names.envs.extend(env_object(n, text));
            let mut w = n.walk();
            stack.extend(n.named_children(&mut w));
        }
    }
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if lang != Lang::Python {
            out.extend(script_use(n, text));
        } else if n.kind() == "class_definition" {
            settings_fields(n, text, &mut out);
        } else if n.kind() == "call" && is_env_type(src(n.child_by_field_name("function").unwrap_or(n), text)) {
            declared(n, text, &mut out);
        } else {
            out.extend(python_use(n, text, &names));
        }
        let mut w = n.walk();
        stack.extend(n.named_children(&mut w));
    }
    out
}

fn is_env_type(f: &str) -> bool {
    f == "Env" || f == "environ.Env" || f == "environs.Env" || f == "environ.FileAwareEnv"
}

/// `env` of `env = environ.Env(…)`.
fn env_object(n: Node, text: &str) -> Option<String> {
    let made = (n.kind() == "assignment").then(|| n.child_by_field_name("right")).flatten()?;
    let left = n.child_by_field_name("left").filter(|l| l.kind() == "identifier")?;
    (made.kind() == "call" && is_env_type(src(made.child_by_field_name("function")?, text))).then(|| src(left, text).to_string())
}

/// The arguments of a call.
fn arguments(call: Node) -> Vec<Node> {
    let Some(args) = call.child_by_field_name("arguments") else { return Vec::new() };
    let mut w = args.walk();
    args.named_children(&mut w).filter(|a| a.kind() != "comment").collect()
}

/// The value of the argument `name=`.
fn keyword<'t>(args: &[Node<'t>], name: &str, text: &str) -> Option<Node<'t>> {
    let is = |a: &&Node| a.kind() == "keyword_argument" && a.child_by_field_name("name").is_some_and(|k| src(k, text) == name);
    args.iter().find(is)?.child_by_field_name("value")
}

/// `environ.Env(DEBUG=(bool, False))`: names with a type and a default.
fn declared(call: Node, text: &str, out: &mut Vec<EnvUse>) {
    for a in arguments(call).into_iter().filter(|a| a.kind() == "keyword_argument") {
        if let Some(k) = a.child_by_field_name("name") {
            out.push(EnvUse::new(src(k, text).into(), k.byte_range(), false));
        }
    }
}

fn assigned<'a>(statement: Node<'a>) -> Option<Node<'a>> {
    (statement.kind() == "expression_statement").then(|| statement.named_child(0)).flatten().filter(|a| a.kind() == "assignment")
}

/// The fields of a `class Settings(BaseSettings)`.
fn settings_fields(class: Node, text: &str, out: &mut Vec<EnvUse>) {
    let (Some(bases), Some(body)) = (class.child_by_field_name("superclasses"), class.child_by_field_name("body")) else { return };
    let mut w = bases.walk();
    if !bases.named_children(&mut w).any(|b| src(b, text).rsplit('.').next() == Some("BaseSettings")) {
        return;
    }
    let mut w = body.walk();
    let statements: Vec<Node> = body.named_children(&mut w).collect();
    let mut prefix = String::new();
    let mut take = |v: Option<Node>| {
        if let Some((p, _)) = v.and_then(|v| plain_string(v, text)) {
            prefix = p;
        }
    };
    for s in &statements {
        // `model_config = SettingsConfigDict(env_prefix="APP_")`, before that `class Config:`.
        if let Some(a) = assigned(*s).filter(|a| a.child_by_field_name("left").is_some_and(|l| src(l, text) == "model_config")) {
            take(a.child_by_field_name("right").filter(|r| r.kind() == "call").and_then(|r| keyword(&arguments(r), "env_prefix", text)));
        }
        if let Some(b) = (s.kind() == "class_definition").then(|| s.child_by_field_name("body")).flatten() {
            let mut w = b.walk();
            for a in b.named_children(&mut w).filter_map(assigned) {
                if a.child_by_field_name("left").is_some_and(|l| src(l, text) == "env_prefix") {
                    take(a.child_by_field_name("right"));
                }
            }
        }
    }
    for a in statements.iter().copied().filter_map(assigned) {
        let (Some(left), Some(ty)) = (a.child_by_field_name("left"), a.child_by_field_name("type")) else { continue };
        let name = src(left, text);
        if left.kind() != "identifier" || name.starts_with('_') || name == "model_config" || src(ty, text).contains("ClassVar") {
            continue;
        }
        let value = a.child_by_field_name("right");
        let field = value.filter(|v| v.kind() == "call" && v.child_by_field_name("function").is_some_and(|f| src(f, text).rsplit('.').next() == Some("Field")));
        let mut needed = value.is_none();
        let mut aliases = Vec::new();
        if let Some(call) = field {
            let args = arguments(call);
            let first = args.first().filter(|a| a.kind() != "keyword_argument");
            needed = first.is_none_or(|a| a.kind() == "ellipsis") && ["default", "default_factory"].iter().all(|k| keyword(&args, k, text).is_none());
            if let Some(v) = ["validation_alias", "alias", "env"].iter().find_map(|k| keyword(&args, k, text)) {
                // One name, or `AliasChoices("A", "B")` of them.
                aliases = if v.kind() == "call" { arguments(v) } else { vec![v] };
                aliases.retain(|a| a.kind() == "string");
            }
        }
        if aliases.is_empty() {
            out.push(EnvUse { name: format!("{prefix}{name}").to_ascii_uppercase(), range: left.byte_range(), needed, field: Some(prefix.clone()) });
        }
        // Any of several names will do.
        let needed = needed && aliases.len() == 1;
        out.extend(aliases.into_iter().filter_map(|a| plain_string(a, text)).map(|(n, r)| EnvUse::new(n, r, needed)));
    }
}

/// The variables of a Compose file: `${X}` and `$X` anywhere, and the names under
/// `environment:`, which its containers get.
pub fn compose_uses(text: &str) -> Vec<EnvUse> {
    let mut out = Vec::new();
    // The indent of `environment:` and that of its entries.
    let mut block: Option<(usize, Option<usize>)> = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let from = at;
        at += line.len();
        let line = line.trim_end();
        let t = line.trim_start_matches(' ');
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        interpolated(line, from, &mut out);
        let indent = line.len() - t.len();
        let item = t.strip_prefix("- ");
        if let Some((parent, own)) = &mut block {
            if indent > *parent || (indent == *parent && item.is_some()) {
                if *own.get_or_insert(indent) == indent {
                    let entry = item.unwrap_or(t).trim_start().trim_start_matches(['"', '\'']);
                    let end = entry.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(entry.len());
                    let start = from + line.len() - entry.len();
                    // `- X` alone passes on the variable of the same name.
                    let passed = item.is_some() && !entry[end..].starts_with('=');
                    if is_name(&entry[..end]) && (item.is_some() || entry[end..].trim_start_matches(['"', '\'']).starts_with(':')) {
                        out.push(EnvUse::new(entry[..end].into(), start..start + end, passed));
                    }
                }
                continue;
            }
            block = None;
        }
        if t.strip_prefix("environment:").is_some_and(|r| r.is_empty() || r.trim_start().starts_with('#')) {
            block = Some((indent, None));
        }
    }
    out
}

/// `${X}`, `${X:-default}` and `$X` of a line that starts at byte `from`; `$$` is a dollar.
fn interpolated(line: &str, from: usize, out: &mut Vec<EnvUse>) {
    let mut i = 0;
    while let Some(d) = line[i..].find('$') {
        let at = i + d + 1;
        i = at;
        if line[at..].starts_with('$') {
            i += 1;
            continue;
        }
        let braced = line[at..].starts_with('{');
        let start = at + usize::from(braced);
        let end = line[start..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(line.len(), |e| start + e);
        if is_name(&line[start..end]) && (!braced || line[end..].contains('}')) {
            // `:-`, `-`, `:+` and `+` say what to do without it; `:?` and `?` stop.
            let optional = braced && line[end..].trim_start_matches(':').starts_with(['-', '+']);
            out.push(EnvUse::new(line[start..end].into(), from + start..from + end, !optional));
            i = end;
        }
    }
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

fn python_use(n: Node, text: &str, names: &Names) -> Option<EnvUse> {
    let environ = |s: &str| s == "os.environ" || (names.environ && s == "environ");
    match n.kind() {
        "call" => {
            let f = src(n.child_by_field_name("function")?, text);
            let config = names.config && f == "config";
            let env = names.envs.iter().any(|e| f.strip_prefix(e.as_str()).is_some_and(|m| m.is_empty() || m.strip_prefix('.').is_some_and(|m| ENV_METHODS.contains(&m))));
            let reads = config || f == "os.getenv" || (names.getenv && f == "getenv") || f.strip_suffix(".get").is_some_and(environ);
            let other = f.strip_suffix(".setdefault").or_else(|| f.strip_suffix(".pop")).is_some_and(environ);
            if !reads && !other && !env {
                return None;
            }
            let args = arguments(n);
            if env {
                // The second argument is the type.
                let (name, range) = plain_string(*args.first()?, text)?;
                return Some(EnvUse::new(name, range, keyword(&args, "default", text).is_none()));
            }
            let (name, range) = plain_string(*args.first()?, text)?;
            let default = args[1..].iter().any(|a| match a.kind() {
                "keyword_argument" => a.child_by_field_name("name").is_some_and(|k| src(k, text) == "default"),
                _ => true,
            });
            Some(EnvUse::new(name, range, reads && !default && !has_fallback(n, text, &["or"])))
        }
        "subscript" if environ(src(n.child_by_field_name("value")?, text)) => {
            let (name, range) = plain_string(n.child_by_field_name("subscript")?, text)?;
            Some(EnvUse::new(name, range, !has_fallback(n, text, &[])))
        }
        _ => None,
    }
}

fn script_use(n: Node, text: &str) -> Option<EnvUse> {
    if !matches!(n.kind(), "member_expression" | "subscript_expression") {
        return None;
    }
    // Vite has some names of its own and leaves the others undefined.
    let vite = match src(n.child_by_field_name("object")?, text) {
        "process.env" => false,
        "import.meta.env" => true,
        _ => return None,
    };
    let (name, range) = match n.child_by_field_name("property") {
        Some(p) => (src(p, text).to_string(), p.byte_range()),
        None => plain_string(n.child_by_field_name("index")?, text)?,
    };
    // `process.env.X!` is TypeScript's "it is there", not a value.
    let fallback = has_fallback(n, text, &["||", "??", "||=", "??="]);
    is_name(&name).then(|| EnvUse::new(name, range, !fallback && !vite))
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
        assert!(u.iter().all(|u| u.field.is_some() || text[u.range.clone()] == u.name));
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
        let t = "const a = process.env.A;\nconst b = process.env.B ?? 'x';\nconst c = process.env['C'] || 1;\nprocess.env.D = '1';\nconst e = process.env[\"E\"];\nx.env.F;\nprocess.env.G ||= 'x';\nimport.meta.env.VITE_H;\n";
        assert_eq!(uses(Lang::JavaScript, t), list(&[("A", true), ("B", false), ("C", false), ("D", false), ("E", true), ("G", false), ("VITE_H", false)]));
        assert_eq!(uses(Lang::TypeScript, "const a: string = process.env.A!;\n"), list(&[("A", true)]));
    }

    #[test]
    fn env_objects() {
        let t = "import environ\nenv = environ.Env(DEBUG=(bool, False))\na = env('A')\nb = env.str('B', default='x')\nc = env.list('C', int)\nenv.read_env('D')\nd = other('E')\n";
        assert_eq!(uses(Lang::Python, t), list(&[("DEBUG", false), ("A", true), ("B", false), ("C", true)]));
    }

    #[test]
    fn settings_classes() {
        let t = "class S(BaseSettings):\n    model_config = SettingsConfigDict(env_prefix='APP_', env_file='.env')\n    url: str\n    debug: bool = False\n    key: str = Field(..., validation_alias='KEY')\n    two: str = Field(validation_alias=AliasChoices('T1', 'T2'))\n    size: int = Field(default=1)\n    _own: int\n    k: ClassVar[int] = 1\n    def f(self):\n        x: int\nclass Other(BaseModel):\n    url: str\n";
        assert_eq!(uses(Lang::Python, t), list(&[("APP_URL", true), ("APP_DEBUG", false), ("KEY", true), ("T1", false), ("T2", false), ("APP_SIZE", false)]));
        let t = "class S(pydantic_settings.BaseSettings):\n    Url: str\n    class Config:\n        env_prefix = 'x_'\n";
        let u = env_uses(Lang::Python, &crate::parse_full(Lang::Python, t, None).unwrap(), t);
        assert_eq!((u[0].name.as_str(), &t[u[0].range.clone()], u[0].field.as_deref()), ("X_URL", "Url", Some("x_")));
        assert!(u[0].is("x_url") && !u[0].is("url"));
    }

    #[test]
    fn compose_files() {
        let t = "services:\r\n  web:\r\n    image: \"app:${TAG:-latest}\"  # ї\r\n    command: run $$HOME $PORT ${HOST:?no} ${bad\r\n    environment:\r\n      - DEBUG=${DEBUG}\r\n      - PASSED\r\n      # - NOT=1\r\n    ports: []\r\n  db:\r\n    environment:\r\n      \"USER\": x\r\n      LIST:\r\n        NESTED: 1\r\n";
        let mut u = compose_uses(t);
        u.sort_by_key(|u| u.range.start);
        assert!(u.iter().all(|u| t[u.range.clone()] == u.name));
        let u: Vec<_> = u.into_iter().map(|u| (u.name, u.needed)).collect();
        assert_eq!(u, list(&[("TAG", false), ("PORT", true), ("HOST", true), ("DEBUG", false), ("DEBUG", true), ("PASSED", true), ("USER", false), ("LIST", false)]));
        assert!(compose_uses("").is_empty());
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
