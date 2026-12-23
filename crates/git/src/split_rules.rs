//! How a large change is proposed to be divided: by plain rules on paths and on the changed
//! lines. What the rules cannot tell apart stays together; the user moves the rest.
//!
//! The proposed messages are English on purpose: they go into the repository's history.

use crate::split::{Split, SplitPart};
use crate::FileStatus;
use std::collections::{BTreeMap, HashMap, HashSet};

/// With more commits of code than this, unrelated files of one folder go together.
const MAX_CODE_GROUPS: usize = 8;
/// A new name shorter than this is too common to link files by.
const MIN_NAME: usize = 4;
/// Lines of a hunk the rules look at.
const LOOK: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SplitKind {
    Formatting,
    Dependencies,
    Rename,
    Code,
    Settings,
    Translations,
    Docs,
}

/// A proposed commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitGroup {
    pub kind: SplitKind,
    pub message: String,
    pub parts: Vec<usize>,
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

fn extension(path: &str) -> &str {
    name_of(path).rsplit_once('.').map_or("", |(_, e)| e)
}

fn is_dependencies(path: &str) -> bool {
    let name = name_of(path).to_ascii_lowercase();
    let listed = [
        "pyproject.toml", "uv.lock", "poetry.lock", "pdm.lock", "pixi.lock", "pipfile", "pipfile.lock", "setup.py", "setup.cfg", "environment.yml",
        "environment.yaml", "package.json", "package-lock.json", "yarn.lock", "pnpm-lock.yaml", "bun.lock", "cargo.toml", "cargo.lock", "go.mod", "go.sum",
        "gemfile", "gemfile.lock", "composer.json", "composer.lock", "constraints.txt",
    ];
    listed.contains(&name.as_str()) || (name.contains("requirements") && matches!(extension(&name), "txt" | "in"))
}

fn is_translation(path: &str) -> bool {
    let ext = extension(path).to_ascii_lowercase();
    if matches!(ext.as_str(), "po" | "pot" | "mo" | "ftl" | "xlf" | "xliff" | "arb" | "resx") {
        return true;
    }
    let folder = folder_of(path).to_ascii_lowercase();
    let named = folder.split('/').any(|d| matches!(d, "locale" | "locales" | "i18n" | "l10n" | "translations" | "lang" | "langs" | "languages"));
    named && matches!(ext.as_str(), "json" | "yml" | "yaml" | "toml" | "properties" | "strings" | "csv")
}

fn is_docs(path: &str) -> bool {
    let (name, ext) = (name_of(path).to_ascii_uppercase(), extension(path).to_ascii_lowercase());
    matches!(ext.as_str(), "md" | "rst" | "adoc" | "mdx")
        || ["README", "CHANGELOG", "LICENSE", "CONTRIBUTING", "AUTHORS", "NOTICE"].iter().any(|n| name == *n || name.starts_with(&format!("{n}.")))
        || matches!(path.split('/').next(), Some("docs" | "doc")) && !matches!(ext.as_str(), "py" | "rs" | "js" | "ts")
}

fn is_settings(path: &str) -> bool {
    let (name, ext) = (name_of(path).to_ascii_lowercase(), extension(path).to_ascii_lowercase());
    path.starts_with(".github/")
        || path.starts_with(".gitlab/")
        || name.starts_with('.')
        || name.starts_with("dockerfile")
        || matches!(name.as_str(), "makefile" | "justfile" | "tox.ini" | "pytest.ini" | "mypy.ini" | "ruff.toml")
        || matches!(ext.as_str(), "yml" | "yaml" | "toml" | "ini" | "cfg")
}

/// `test_orders.py`, `orders_test.go`, `orders.spec.ts` are tests of `orders`.
fn test_of(path: &str) -> Option<&str> {
    let name = name_of(path);
    let stem = name.split_once('.').map_or(name, |(s, _)| s);
    if let Some(s) = stem.strip_prefix("test_").or_else(|| stem.strip_suffix("_test")).or_else(|| stem.strip_suffix("_tests")) {
        return Some(s);
    }
    (name.contains(".test.") || name.contains(".spec.")).then_some(stem)
}

fn is_test(path: &str) -> bool {
    test_of(path).is_some() || name_of(path) == "conftest.py" || folder_of(path).split('/').any(|d| matches!(d, "tests" | "test" | "__tests__"))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `line` without the spaces that mean nothing. Spaces in quotes stay, and so does one between
/// two words.
fn squeezed(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut gap = false;
    for c in line.trim().chars() {
        if quote.is_none() && c.is_whitespace() {
            gap = true;
            continue;
        }
        if gap && is_word(c) && out.chars().next_back().is_some_and(is_word) {
            out.push(' ');
        }
        gap = false;
        out.push(c);
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            None if matches!(c, '"' | '\'' | '`') => quote = Some(c),
            _ => {}
        }
    }
    out
}

/// Whether the lines differ in spacing and blank lines only. Where the indentation is part of
/// the language, it has to stay.
fn only_formatting(old: &[&str], new: &[&str], indented: bool) -> bool {
    let full = |lines: &[&str]| -> Vec<(usize, String)> {
        let indent = |l: &str| if indented { l.len() - l.trim_start().len() } else { 0 };
        lines.iter().filter(|l| !l.trim().is_empty()).map(|l| (indent(l), squeezed(l))).collect()
    };
    old.len() <= LOOK && new.len() <= LOOK && full(old) == full(new)
}

/// The words and the signs of a line.
fn tokens<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    for l in lines.iter().take(LOOK) {
        let mut rest = l.trim();
        while let Some(c) = rest.chars().next() {
            let len = if is_word(c) { rest.find(|c| !is_word(c)).unwrap_or(rest.len()) } else { c.len_utf8() };
            if !c.is_whitespace() {
                out.push(&rest[..len]);
            }
            rest = &rest[len..];
        }
        out.push("\n");
    }
    out
}

/// The one name that became another, if nothing else changed.
fn renamed(old: &[&str], new: &[&str]) -> Option<(String, String)> {
    let (a, b) = (tokens(old), tokens(new));
    if a.len() != b.len() {
        return None;
    }
    let mut diff = a.iter().zip(&b).filter(|(x, y)| x != y);
    let (x, y) = diff.next()?;
    let name = |s: &str| s.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_');
    (name(x) && name(y) && diff.all(|d| d == (x, y))).then(|| (x.to_string(), y.to_string()))
}

/// Names the added lines define.
fn defined<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    for l in lines.iter().take(LOOK) {
        let mut words = l.split(|c: char| !is_word(c)).filter(|w| !w.is_empty());
        while let Some(w) = words.next() {
            if matches!(w, "def" | "class" | "fn" | "struct" | "enum" | "trait" | "function" | "interface" | "func") {
                out.extend(words.next().filter(|n| n.chars().count() >= MIN_NAME));
                break;
            }
            if !matches!(w, "async" | "pub" | "crate" | "export" | "default" | "static" | "public" | "private") {
                break;
            }
        }
    }
    out
}

struct Sets(Vec<usize>);

impl Sets {
    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a.max(b)] = a.min(b);
    }
}

/// Divides what is not in `split.left`. `message` is the change's own message, if there is one:
/// the largest commit of code gets it.
pub(crate) fn propose(split: &Split, message: &str) -> Vec<SplitGroup> {
    let left: HashSet<usize> = split.left.iter().copied().collect();
    let mut by_kind: BTreeMap<SplitKind, Vec<usize>> = BTreeMap::new();
    let mut code = Vec::new();
    let mut renames: Vec<(usize, (String, String))> = Vec::new();
    for (i, part) in split.parts.iter().enumerate().filter(|(i, _)| !left.contains(i)) {
        let file = &split.files[part.file];
        let path = file.path.as_str();
        let kind = if is_dependencies(path) {
            Some(SplitKind::Dependencies)
        } else if is_translation(path) {
            Some(SplitKind::Translations)
        } else if is_docs(path) {
            Some(SplitKind::Docs)
        } else if file.status == Some(FileStatus::Renamed) {
            let stem = |p: &str| name_of(p).split_once('.').map_or(name_of(p), |(s, _)| s).to_string();
            renames.push((i, (stem(file.old_path.as_deref().unwrap_or_default()), stem(path))));
            continue;
        } else if file.status == Some(FileStatus::Modified) && !file.binary {
            let (old, new) = split.lines(i);
            let indented = matches!(extension(path), "py" | "pyi" | "yml" | "yaml" | "pug" | "sass" | "coffee" | "nim") || name_of(path) == "Makefile";
            if only_formatting(&old, &new, indented) {
                Some(SplitKind::Formatting)
            } else if let Some(pair) = renamed(&old, &new) {
                renames.push((i, pair));
                continue;
            } else {
                None
            }
        } else {
            None
        };
        match kind.or_else(|| is_settings(path).then_some(SplitKind::Settings)) {
            Some(k) => by_kind.entry(k).or_default().push(i),
            None => code.push(i),
        }
    }

    // A name that changed in one place only is an ordinary edit.
    let mut uses: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (i, pair) in renames {
        uses.entry(pair).or_default().push(i);
    }
    let mut groups = Vec::new();
    for ((a, b), parts) in uses {
        let file_renamed = parts.iter().any(|&p| split.file(p).status == Some(FileStatus::Renamed));
        if parts.len() < 2 && !file_renamed {
            code.extend(parts);
        } else if a == b {
            // The file moved to another folder under its name.
            groups.push(SplitGroup { kind: SplitKind::Rename, message: format!("Move {a}"), parts });
        } else {
            groups.push(SplitGroup { kind: SplitKind::Rename, message: format!("Rename {a} to {b}"), parts });
        }
    }
    code.sort_unstable();
    let mut code = code_groups(split, &code);
    if let Some(main) = code.iter_mut().max_by_key(|g| g.parts.iter().map(|&p| size(&split.parts[p])).sum::<usize>()).filter(|_| !message.trim().is_empty()) {
        main.message = message.trim().to_string();
    }
    groups.extend(code);
    for (kind, parts) in by_kind {
        let text = match kind {
            SplitKind::Formatting => "Reformat code",
            SplitKind::Dependencies => "Update dependencies",
            SplitKind::Settings => "Update settings",
            SplitKind::Translations => "Update translations",
            SplitKind::Docs => "Update documentation",
            SplitKind::Rename | SplitKind::Code => continue,
        };
        groups.push(SplitGroup { kind, message: text.into(), parts });
    }
    groups.sort_by_key(|g| g.kind);
    if let [only] = &mut groups[..] {
        if !message.trim().is_empty() {
            only.message = message.trim().to_string();
        }
    }
    groups
}

fn size(p: &SplitPart) -> usize {
    p.old.len() + p.new.len()
}

/// Files of code that belong together: a test with what it tests, and a file that uses a name
/// with the one that now defines it.
fn code_groups(split: &Split, parts: &[usize]) -> Vec<SplitGroup> {
    let mut files: Vec<usize> = parts.iter().map(|&p| split.parts[p].file).collect();
    files.dedup();
    let place: HashMap<usize, usize> = files.iter().enumerate().map(|(i, &f)| (f, i)).collect();
    let path = |i: usize| split.files[files[i]].path.as_str();
    let mut sets = Sets((0..files.len()).collect());

    let mut stems: HashMap<&str, Vec<usize>> = HashMap::new();
    for i in (0..files.len()).filter(|&i| !is_test(path(i))) {
        let name = name_of(path(i));
        stems.entry(name.split_once('.').map_or(name, |(s, _)| s)).or_default().push(i);
    }
    for i in 0..files.len() {
        for &other in test_of(path(i)).and_then(|s| stems.get(s)).into_iter().flatten() {
            sets.join(i, other);
        }
    }

    let mut defines: HashMap<&str, usize> = HashMap::new();
    let mut twice: HashSet<&str> = HashSet::new();
    let added: Vec<(usize, Vec<&str>)> = parts.iter().map(|&p| (place[&split.parts[p].file], split.lines(p).1)).collect();
    for (file, lines) in &added {
        for name in defined(lines) {
            if defines.insert(name, *file).is_some_and(|f| f != *file) {
                twice.insert(name);
            }
        }
    }
    for (file, lines) in &added {
        for w in lines.iter().take(LOOK).flat_map(|l| l.split(|c: char| !is_word(c))) {
            // A name two files define says nothing about which one is meant.
            if let Some(&d) = defines.get(w).filter(|d| *d != file && !twice.contains(w)) {
                sets.join(*file, d);
            }
        }
    }

    let count = |sets: &mut Sets| (0..files.len()).filter(|&i| sets.root(i) == i).count();
    if count(&mut sets) > MAX_CODE_GROUPS {
        let mut folders: HashMap<&str, usize> = HashMap::new();
        for i in 0..files.len() {
            match folders.get(folder_of(path(i))) {
                Some(&first) => sets.join(first, i),
                None => {
                    folders.insert(folder_of(path(i)), i);
                }
            }
        }
    }

    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &p in parts {
        groups.entry(sets.root(place[&split.parts[p].file])).or_default().push(p);
    }
    groups.into_values().map(|parts| SplitGroup { kind: SplitKind::Code, message: code_message(split, &parts), parts }).collect()
}

fn code_message(split: &Split, parts: &[usize]) -> String {
    let mut files: Vec<usize> = parts.iter().map(|&p| split.parts[p].file).collect();
    files.dedup();
    let (tests, code): (Vec<usize>, Vec<usize>) = files.iter().partition(|&&f| is_test(&split.files[f].path));
    let shown = if code.is_empty() { &tests } else { &code };
    let all = |s: FileStatus| shown.iter().all(|&f| split.files[f].status == Some(s));
    let verb = match () {
        _ if all(FileStatus::Added) => "Add",
        _ if all(FileStatus::Deleted) => "Remove",
        _ => "Change",
    };
    let name = |f: usize| name_of(&split.files[f].path);
    let what = match shown[..] {
        [a] => name(a).to_string(),
        [a, b] => format!("{} and {}", name(a), name(b)),
        [a, ..] => format!("{} and {} more files", name(a), shown.len() - 1),
        [] => String::new(),
    };
    let with = if code.is_empty() || tests.is_empty() { "" } else { " with tests" };
    format!("{verb} {what}{with}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacing_is_told_from_meaning() {
        let same = |a: &str, b: &str, i| only_formatting(&a.lines().collect::<Vec<_>>(), &b.lines().collect::<Vec<_>>(), i);
        assert!(same("x=1\ny = 2", "x = 1\n\ny = 2", true));
        assert!(same("", "\n", true));
        // Indentation is part of Python, not of JavaScript.
        assert!(!same("    f()", "f()", true));
        assert!(same("    f()", "f()", false));
        // Spaces in a string and between words mean something.
        assert!(!same("x = 'a b'", "x = 'ab'", true));
        assert!(!same("return x", "returnx", true));
        assert!(!same("x = 1", "x = 2", true));
        assert_eq!(squeezed(r#"f( "a \" b" ,  'є  ж' )"#), r#"f("a \" b",'є  ж')"#);
    }

    #[test]
    fn one_name_became_another() {
        assert_eq!(renamed(&["def load(a):", "  return load.x"], &["def fetch(a):", "  return fetch.x"]), Some(("load".into(), "fetch".into())));
        assert_eq!(renamed(&["a = load(1)"], &["a = fetch(2)"]), None);
        assert_eq!(renamed(&["a = 1"], &["a = 2"]), None);
        assert_eq!(renamed(&["load()"], &["load(1)"]), None);
        assert_eq!(renamed(&["назва()"], &["ім_я()"]), Some(("назва".into(), "ім_я".into())));
    }

    #[test]
    fn kinds_of_paths() {
        assert!(is_dependencies("requirements-dev.txt") && is_dependencies("a/uv.lock") && !is_dependencies("requirements.md"));
        assert!(is_translation("app/locales/uk.json") && is_translation("x/uk.po") && !is_translation("app/data/uk.json"));
        assert!(is_docs("README") && is_docs("docs/img/a.png") && !is_docs("docs/conf.py") && !is_docs("readme_reader.py"));
        assert!(is_settings(".github/workflows/ci.yml") && is_settings("Dockerfile.dev") && !is_settings("app/main.py"));
        assert_eq!((test_of("tests/test_a.py"), test_of("a_test.go"), test_of("b/a.spec.ts"), test_of("contest.py")), (Some("a"), Some("a"), Some("a"), None));
    }

    #[test]
    fn names_in_definitions() {
        assert_eq!(defined(&["def total(x):", "    async def later():", "pub fn begin() {", "x = total", "class A:", "export default function Shown() {"]), ["total", "later", "begin", "Shown"]);
    }
}
