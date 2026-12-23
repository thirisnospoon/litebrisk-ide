//! What a newer Python takes away: modules and functions removed from the standard library
//! or deprecated in it, and the version a project says it needs. The rewriting itself is
//! ruff's (`UP` rules).

use crate::project::Project;
use i18n::trf;
use std::collections::HashMap;
use tree_sitter::Node;

/// A minor version of Python 3.
pub type Minor = u32;

pub const TARGETS: std::ops::RangeInclusive<Minor> = 9..=14;

/// Module, the version without it, what to use.
const MODULES: &[(&str, Minor, &str)] = &[
    ("macpath", 8, "os.path"),
    ("dummy_threading", 9, "threading"),
    ("_dummy_thread", 9, "threading"),
    ("formatter", 10, ""),
    ("parser", 10, "ast"),
    ("symbol", 10, "ast"),
    ("binhex", 11, "binascii"),
    ("asynchat", 12, "asyncio"),
    ("asyncore", 12, "asyncio"),
    ("distutils", 12, "setuptools"),
    ("imp", 12, "importlib"),
    ("smtpd", 12, "aiosmtpd"),
    ("aifc", 13, ""),
    ("audioop", 13, ""),
    ("cgi", 13, "urllib.parse, email.message"),
    ("cgitb", 13, "traceback"),
    ("chunk", 13, ""),
    ("crypt", 13, "bcrypt, argon2-cffi"),
    ("imghdr", 13, "filetype"),
    ("lib2to3", 13, "libcst"),
    ("mailcap", 13, "mimetypes"),
    ("msilib", 13, ""),
    ("nis", 13, ""),
    ("nntplib", 13, ""),
    ("ossaudiodev", 13, ""),
    ("pipes", 13, "subprocess, shlex"),
    ("sndhdr", 13, "filetype"),
    ("spwd", 13, ""),
    ("sunau", 13, ""),
    ("telnetlib", 13, "telnetlib3"),
    ("uu", 13, "base64"),
    ("xdrlib", 13, ""),
];

/// A name in a module, the version without it, what to use.
const REMOVED: &[(&str, Minor, &str)] = &[
    ("time.clock", 8, "time.perf_counter"),
    ("platform.linux_distribution", 8, "platform.freedesktop_os_release"),
    ("platform.dist", 8, "platform.freedesktop_os_release"),
    ("platform.popen", 8, "subprocess.run"),
    ("fractions.gcd", 9, "math.gcd"),
    ("base64.encodestring", 9, "base64.encodebytes"),
    ("base64.decodestring", 9, "base64.decodebytes"),
    ("xml.etree.cElementTree", 9, "xml.etree.ElementTree"),
    ("plistlib.readPlist", 9, "plistlib.load"),
    ("plistlib.writePlist", 9, "plistlib.dump"),
    ("sys.setcheckinterval", 9, "sys.setswitchinterval"),
    ("collections.Callable", 10, "collections.abc.Callable"),
    ("collections.Container", 10, "collections.abc.Container"),
    ("collections.Hashable", 10, "collections.abc.Hashable"),
    ("collections.Iterable", 10, "collections.abc.Iterable"),
    ("collections.Iterator", 10, "collections.abc.Iterator"),
    ("collections.Mapping", 10, "collections.abc.Mapping"),
    ("collections.MutableMapping", 10, "collections.abc.MutableMapping"),
    ("collections.MutableSequence", 10, "collections.abc.MutableSequence"),
    ("collections.MutableSet", 10, "collections.abc.MutableSet"),
    ("collections.Sequence", 10, "collections.abc.Sequence"),
    ("collections.Set", 10, "collections.abc.Set"),
    ("collections.Sized", 10, "collections.abc.Sized"),
    ("asyncio.coroutine", 11, "async def"),
    ("inspect.getargspec", 11, "inspect.getfullargspec"),
    ("inspect.formatargspec", 11, "inspect.signature"),
    ("gettext.lgettext", 11, "gettext.gettext"),
    ("gettext.ldgettext", 11, "gettext.dgettext"),
    ("gettext.lngettext", 11, "gettext.ngettext"),
    ("configparser.SafeConfigParser", 12, "configparser.ConfigParser"),
    ("importlib.find_loader", 12, "importlib.util.find_spec"),
    ("importlib.abc.Finder", 12, "importlib.abc.MetaPathFinder"),
    ("locale.format", 12, "locale.format_string"),
    ("pkgutil.ImpImporter", 12, "importlib"),
    ("pkgutil.ImpLoader", 12, "importlib"),
    ("sqlite3.OptimizedUnicode", 12, "str"),
    ("sqlite3.enable_shared_cache", 12, "cache=shared"),
    ("ssl.match_hostname", 12, "SSLContext.check_hostname"),
    ("ssl.wrap_socket", 12, "SSLContext.wrap_socket"),
    ("locale.resetlocale", 13, "locale.setlocale(locale.LC_ALL, \"\")"),
    ("re.template", 13, ""),
    ("typing.io", 13, "typing"),
    ("typing.re", 13, "typing"),
    ("unittest.findTestCases", 13, "unittest.TestLoader"),
    ("unittest.getTestCaseNames", 13, "unittest.TestLoader"),
    ("unittest.makeSuite", 13, "unittest.TestLoader"),
    ("ast.Num", 14, "ast.Constant"),
    ("ast.Str", 14, "ast.Constant"),
    ("ast.Bytes", 14, "ast.Constant"),
    ("ast.NameConstant", 14, "ast.Constant"),
    ("ast.Ellipsis", 14, "ast.Constant"),
    ("asyncio.AbstractChildWatcher", 14, ""),
    ("asyncio.SafeChildWatcher", 14, ""),
    ("asyncio.ThreadedChildWatcher", 14, ""),
    ("importlib.abc.ResourceReader", 14, "importlib.resources.abc.TraversableResources"),
    ("importlib.abc.Traversable", 14, "importlib.resources.abc.Traversable"),
    ("importlib.abc.TraversableResources", 14, "importlib.resources.abc.TraversableResources"),
    ("pkgutil.find_loader", 14, "importlib.util.find_spec"),
    ("pkgutil.get_loader", 14, "importlib.util.find_spec"),
    ("sqlite3.version", 14, "sqlite3.sqlite_version"),
    ("sqlite3.version_info", 14, "sqlite3.sqlite_version_info"),
    ("urllib.parse.Quoter", 14, "urllib.parse.quote"),
    ("urllib.request.FancyURLopener", 14, "urllib.request.urlopen"),
    ("urllib.request.URLopener", 14, "urllib.request.urlopen"),
];

/// Still there, with a warning when it is used.
const DEPRECATED: &[(&str, Minor, &str)] = &[
    ("threading.activeCount", 10, "threading.active_count"),
    ("threading.currentThread", 10, "threading.current_thread"),
    ("locale.getdefaultlocale", 11, "locale.getlocale"),
    ("datetime.datetime.utcfromtimestamp", 12, "datetime.fromtimestamp(…, tz=datetime.UTC)"),
    ("datetime.datetime.utcnow", 12, "datetime.now(tz=datetime.UTC)"),
    ("asyncio.get_event_loop_policy", 14, "asyncio.run(…, loop_factory=…)"),
    ("asyncio.iscoroutinefunction", 14, "inspect.iscoroutinefunction"),
    ("asyncio.set_event_loop_policy", 14, "asyncio.run(…, loop_factory=…)"),
    ("codecs.open", 14, "open"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Loss {
    Module,
    Name,
    Deprecated,
}

/// Something the project uses that is not in the target version, or will go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost {
    pub rel: String,
    pub line: usize,
    pub col: usize,
    pub loss: Loss,
    pub message: String,
    /// In a `try` or an `if`: the file may already be ready for it.
    pub guarded: bool,
}

/// What Python 3.`target` breaks, by file and line.
pub fn lost(p: &Project, target: Minor, text_of: impl Fn(&str) -> Option<String>) -> Vec<Lost> {
    let mut out = Vec::new();
    for (i, f) in p.files.iter().enumerate() {
        // A module of the project with the same name is not the standard one.
        let theirs = |m: &str| p.module(i, m.split('.').next().unwrap_or(m)).is_none();
        let mut bound: HashMap<&str, String> = HashMap::new();
        for im in f.facts.imports.iter().filter(|im| im.level == 0 && theirs(&im.module)) {
            let top = im.module.split('.').next().unwrap_or(&im.module);
            let full = match &im.name {
                Some(n) => format!("{}.{n}", im.module),
                None => im.module.clone(),
            };
            let mut push = |loss, message| out.push(Lost { rel: f.rel.clone(), line: im.line, col: 0, loss, message, guarded: im.guarded });
            if let Some((m, v, new)) = MODULES.iter().find(|m| m.0 == top && m.1 <= target) {
                push(Loss::Module, message(m, *v, new, false));
                continue;
            }
            if let Some((loss, text)) = check(&full, target) {
                push(loss, text);
                continue;
            }
            let what = if im.name.is_none() && im.bound == top { top.to_string() } else { full };
            bound.insert(&im.bound, what);
        }
        if bound.is_empty() || !bound.values().any(|b| concerns(b)) {
            continue;
        }
        let Some(text) = text_of(&f.rel) else { continue };
        let Some(tree) = syntax::parse_full(syntax::Lang::Python, &text, None) else { continue };
        attributes(&tree, &text, |n, name| {
            let Some((root, rest)) = name.split_once('.') else { return };
            let Some(full) = bound.get(root) else { return };
            if let Some((loss, message)) = check(&format!("{full}.{rest}"), target) {
                let at = n.start_position();
                let col = text.get(n.start_byte() - at.column..n.start_byte()).map_or(0, |s| s.chars().count());
                out.push(Lost { rel: f.rel.clone(), line: at.row, col, loss, message, guarded: false });
            }
        });
    }
    out
}

fn message(name: &str, version: Minor, new: &str, deprecated: bool) -> String {
    let v = format!("3.{version}");
    let args = [("name", name), ("version", v.as_str()), ("new", new)];
    match (deprecated, new.is_empty()) {
        (false, true) => trf("`{name}` was removed in Python {version}", &args),
        (false, false) => trf("`{name}` was removed in Python {version}: use `{new}`", &args),
        (true, _) => trf("`{name}` is deprecated since Python {version}: use `{new}`", &args),
    }
}

fn check(full: &str, target: Minor) -> Option<(Loss, String)> {
    let at = |list: &'static [(&'static str, Minor, &'static str)]| list.iter().find(|x| x.0 == full && x.1 <= target);
    if let Some((n, v, new)) = at(REMOVED) {
        return Some((Loss::Name, message(n, *v, new, false)));
    }
    at(DEPRECATED).map(|(n, v, new)| (Loss::Deprecated, message(n, *v, new, true)))
}

/// Whether something of the module or class is in the tables.
fn concerns(module: &str) -> bool {
    REMOVED.iter().chain(DEPRECATED).any(|x| x.0.strip_prefix(module).is_some_and(|r| r.starts_with('.')))
}

/// Every `a.b.c` of names, the longest and what it begins with.
fn attributes<'t>(tree: &'t tree_sitter::Tree, text: &str, mut found: impl FnMut(Node<'t>, &str)) {
    let mut c = tree.walk();
    loop {
        let n = c.node();
        if n.kind() == "attribute" {
            if let Some(s) = text.get(n.byte_range()).filter(|s| crate::facts::is_dotted(s)) {
                found(n, s);
            }
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return;
            }
        }
    }
}

/// The oldest Python 3 a `pyproject.toml` allows.
pub fn needs(text: &str) -> Option<Minor> {
    let value = requirement(text)?;
    let at = lower_bound(&text[value.clone()])?;
    text[value][at].parse().ok()
}

/// Where the value of `requires-python`, or of Poetry's `python`, is between its quotes.
fn requirement(text: &str) -> Option<std::ops::Range<usize>> {
    let mut section = "";
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let body = line.trim();
        if body.starts_with('[') {
            section = body.split('#').next().unwrap_or("").trim().trim_matches(['[', ']']).trim();
        } else if let Some((key, value)) = line.split_once('=') {
            let poetry = section == "tool.poetry.dependencies" && key.trim() == "python";
            if poetry || section == "project" && key.trim() == "requires-python" {
                let quote = value.trim_start().chars().next().filter(|c| matches!(c, '"' | '\''))?;
                let from = start + key.len() + 1 + value.find(quote)? + 1;
                let to = from + text[from..].find([quote, '\n']).filter(|&i| text[from + i..].starts_with(quote))?;
                return Some(from..to);
            }
        }
        start += line.len();
    }
    None
}

/// The digits of `N` in `>=3.N`, `^3.N`, `~=3.N` or `==3.N`.
fn lower_bound(spec: &str) -> Option<std::ops::Range<usize>> {
    let mut start = 0;
    for part in spec.split_inclusive(',') {
        let trimmed = part.trim_start();
        let rest = [">=", "~=", "==", "^", "~"].iter().find_map(|op| trimmed.strip_prefix(op));
        if let Some(rest) = rest.map(str::trim_start).and_then(|r| r.strip_prefix("3.")) {
            let from = start + part.len() - rest.len();
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            return (digits > 0).then_some(from..from + digits);
        }
        start += part.len();
    }
    None
}

/// `pyproject.toml` that needs at least Python 3.`target`. None when it does not say which
/// Python it needs, or already needs that.
pub fn raise(text: &str, target: Minor) -> Option<String> {
    let value = requirement(text)?;
    let spec = &text[value.clone()];
    let now: Minor = spec[lower_bound(spec)?].parse().ok()?;
    if now >= target {
        return None;
    }
    let parts: Vec<String> = spec
        .split(',')
        .filter(|p| {
            // `<3.13` would leave nothing for 3.13.
            let upper = p.trim().strip_prefix('<').map(|r| (r.starts_with('='), r.trim_start_matches('=').trim()));
            let limit = upper.and_then(|(incl, r)| Some((incl, r.strip_prefix("3.")?.split('.').next()?.parse::<Minor>().ok()?)));
            limit.is_none_or(|(incl, m)| m > target || incl && m == target)
        })
        .map(|p| match lower_bound(p) {
            Some(at) => {
                // A patch version belongs to the old one.
                let rest = p[at.end..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
                format!("{}{target}{rest}", &p[..at.start])
            }
            None => p.to_string(),
        })
        .collect();
    let mut out = text.to_string();
    out.replace_range(value, parts.join(",").trim());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::project;

    #[test]
    fn what_is_gone() {
        let a = "import cgi\nimport asyncio, datetime as dt\nfrom datetime import datetime\nfrom collections import Mapping\ntry:\n    import distutils.core\nexcept ImportError:\n    pass\nx = 'я'; asyncio.iscoroutinefunction(f)\ndatetime.utcnow()\ndt.datetime.utcnow()\nself.datetime.utcnow()\n";
        let p = project(&[("a.py", a), ("pipes.py", ""), ("b.py", "import pipes\nimport os.path\nos.path.join\n")]);
        let at = |v| lost(&p, v, |_| Some(a.to_string())).into_iter().map(|l| (l.rel, l.line, l.col, l.loss, l.guarded)).collect::<Vec<_>>();
        let l = |line, col, loss, guarded| ("a.py".to_string(), line, col, loss, guarded);
        assert_eq!(at(14), [
            l(0, 0, Loss::Module, false),
            l(3, 0, Loss::Name, false),
            l(5, 0, Loss::Module, true),
            l(8, 9, Loss::Deprecated, false),
            l(9, 0, Loss::Deprecated, false),
            l(10, 0, Loss::Deprecated, false)
        ]);
        assert_eq!(at(10), [l(3, 0, Loss::Name, false)]);
        assert!(at(9).is_empty());
    }

    #[test]
    fn the_version_a_project_needs() {
        let t = "[project]\r\nname = \"a\"\r\nrequires-python = \">=3.9.2, <3.13\" # x\r\n";
        assert_eq!(needs(t), Some(9));
        assert_eq!(raise(t, 12).unwrap(), "[project]\r\nname = \"a\"\r\nrequires-python = \">=3.12, <3.13\" # x\r\n");
        assert_eq!(raise(t, 13).unwrap(), "[project]\r\nname = \"a\"\r\nrequires-python = \">=3.13\" # x\r\n");
        assert_eq!(raise(t, 9), None);
        let poetry = "[tool.poetry.dependencies]\npython = '^3.10'\n";
        assert_eq!(raise(poetry, 13).unwrap(), "[tool.poetry.dependencies]\npython = '^3.13'\n");
        for no in ["", "[tool.x]\nrequires-python = \">=3.9\"\n", "[project]\nrequires-python = \">=3.9\n", "[project]\nrequires-python = \"\"\n", "[project]\nrequires-python = 3\n"] {
            assert_eq!(raise(no, 13), None, "{no}");
        }
    }
}
