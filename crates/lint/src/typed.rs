//! What of ty's findings is not shown: those a comment for another type checker already
//! answers, and two kinds that are no mistakes. Not in projects that configure ty, which see
//! what `ty check` tells them.
//!
//! ty itself takes a bare `# type: ignore` and its own `# ty: ignore[rule]`. Here are the
//! rest: `# type: ignore[code]`, `# pyright: ignore` with or without rules, both on the first
//! or the last line of the finding, and for a whole file `# mypy: ignore-errors`,
//! `# mypy: disable-error-code="…"` and `# pyright: reportRule=false`.

use crate::{Diagnostic, Pos};
use std::collections::HashMap;
use std::path::PathBuf;

/// What no comment about types answers: the name or the module is not there, the code fails.
const ABOUT_CODE: &[&str] = &["invalid-syntax", "unresolved-reference", "possibly-unresolved-reference", "import-not-found", "division-by-zero", "deprecated"];

/// The codes of mypy and the rules of Pyright that switch a kind of finding off in a whole
/// file, with ty's rules for the same.
const SAME: &[(&[&str], &[&str])] = &[
    (&["attr-defined", "reportAttributeAccessIssue"], &["missing-attribute", "missing-module-member", "possibly-missing-attribute", "possibly-missing-submodule"]),
    (&["union-attr", "reportOptionalMemberAccess"], &["missing-union-attribute"]),
    (&["arg-type", "reportArgumentType"], &["invalid-argument-type"]),
    (&["call-arg", "reportCallIssue"], &["missing-argument", "unknown-argument", "too-many-positional-arguments", "parameter-already-assigned"]),
    (&["call-overload", "reportCallIssue"], &["no-matching-overload"]),
    (&["assignment", "reportAssignmentType"], &["invalid-assignment", "invalid-parameter-default"]),
    (&["return-value", "return", "reportReturnType"], &["invalid-explicit-return", "invalid-implicit-return"]),
    (&["index", "reportIndexIssue", "reportOptionalSubscript"], &["not-subscriptable"]),
    (&["operator", "reportOperatorIssue", "reportOptionalOperand"], &["unsupported-operator"]),
    (
        &["override", "reportIncompatibleMethodOverride", "reportIncompatibleVariableOverride"],
        &["incompatible-method-override", "incompatible-attribute-override", "incompatible-mutable-override", "incompatible-property-override", "lost-keyword-for-regular-parameter"],
    ),
];

/// The comment of a line, from its first `#` outside a string that ends on the line.
fn comment(line: &str) -> Option<&str> {
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match quote {
            _ if escaped => escaped = false,
            Some(_) if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            None if c == '#' => return Some(&line[i..]),
            None if matches!(c, '"' | '\'') => quote = Some(c),
            _ => {}
        }
    }
    // An apostrophe of a string begun above hides the comment: better any `#` than none.
    quote.and_then(|_| line.rfind('#')).map(|i| &line[i..])
}

/// The parts of a comment: `# type: ignore[x]  # noqa` is two.
fn parts(comment: &str) -> impl Iterator<Item = &str> {
    comment.split('#').map(str::trim)
}

fn after<'a>(part: &'a str, tool: &str, word: &str) -> Option<&'a str> {
    part.strip_prefix(tool)?.trim_start().strip_prefix(':')?.trim_start().strip_prefix(word)
}

/// Whether the comment of `line` asks a type checker not to report it.
fn ignored(line: &str) -> bool {
    let Some(comment) = comment(line).filter(|c| c.contains("ignore")) else { return false };
    let asks = |part: &str| {
        let rest = after(part, "type", "ignore").or_else(|| after(part, "pyright", "ignore"))?;
        let Some(codes) = rest.trim_start().strip_prefix('[') else { return Some(!rest.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_'))) };
        // `[ty:rule]` is for ty, which has applied it.
        Some(codes.split(']').next().unwrap_or("").split(',').map(str::trim).any(|c| !c.is_empty() && !c.starts_with("ty:")))
    };
    parts(comment).any(|p| asks(p) == Some(true))
}

/// What comments switch off in the whole file.
#[derive(Default)]
struct OfFile {
    all: bool,
    codes: Vec<String>,
}

impl OfFile {
    fn read(text: &str) -> OfFile {
        let mut out = OfFile::default();
        if !text.contains("mypy") && !text.contains("pyright") {
            return out;
        }
        for line in text.lines().map(str::trim_start).filter(|l| l.starts_with('#')) {
            let line = line.trim_start_matches('#').trim();
            if let Some(options) = after(line, "mypy", "") {
                // A comma parts options, and codes between quotes.
                let outside = options.split('"').step_by(2).collect::<Vec<_>>().join("");
                out.all |= outside.split(',').any(|o| {
                    let (key, value) = o.split_once('=').unwrap_or((o, "true"));
                    key.trim().replace('_', "-") == "ignore-errors" && value.trim().eq_ignore_ascii_case("true")
                });
                if let Some(rest) = options.replace('_', "-").split("disable-error-code").nth(1).and_then(|r| r.trim_start().strip_prefix('=')) {
                    let rest = rest.trim_start();
                    let codes = match rest.strip_prefix('"') {
                        Some(r) => r.split('"').next().unwrap_or(""),
                        None => rest.split(',').next().unwrap_or(""),
                    };
                    out.codes.extend(codes.split(',').map(|c| c.trim().to_string()));
                }
            } else if let Some(options) = after(line, "pyright", "") {
                out.codes.extend(options.split(',').filter_map(|o| o.split_once('=')).filter(|(_, v)| matches!(v.trim(), "false" | "none" | "\"none\"")).map(|(k, _)| k.trim().to_string()));
            }
        }
        out
    }

    fn silences(&self, rule: &str) -> bool {
        self.all || SAME.iter().any(|(theirs, ty)| ty.contains(&rule) && theirs.iter().any(|t| self.codes.iter().any(|c| c == t)))
    }
}

/// The text of a finding, `None` when the file has changed and the place is gone.
fn between(lines: &[&str], start: Pos, end: Pos) -> Option<String> {
    let mut out = String::new();
    for (row, line) in lines.get(start.line..=end.line)?.iter().enumerate() {
        let from = if row == 0 { start.col } else { 0 };
        let to = if start.line + row == end.line { end.col } else { usize::MAX };
        out.extend(line.chars().take(to).skip(from));
        out.push(' ');
    }
    Some(out)
}

/// `max(d, key=d.get)`: `get` may give None for a key that is not there, but these are the
/// keys of `d`.
fn by_own_values(call: &str) -> bool {
    let call: String = call.chars().filter(|c| !c.is_whitespace()).collect();
    let Some(args) = ["max(", "min(", "sorted("].iter().find_map(|f| call.strip_prefix(f)) else { return false };
    let Some((of, rest)) = args.split_once(",key=") else { return false };
    let of = of.strip_suffix(".keys()").unwrap_or(of);
    let plain = !of.is_empty() && of.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
    plain && rest.strip_prefix(of).and_then(|r| r.strip_prefix(".get")).is_some_and(|r| r.starts_with([',', ')']))
}

fn no_mistake(d: &Diagnostic, lines: &[&str]) -> bool {
    match d.code.as_str() {
        // `-> Iterator[T]` under `@contextmanager` is what the standard library documented for years.
        "deprecated" => d.message.contains("contextmanager") && d.message.contains("Iterator["),
        // What ty could not work out may well have the attribute; None never does.
        "missing-union-attribute" => {
            let union = d.message.rsplit(" in union `").next().unwrap_or("");
            let unknown = union.split(" | ").any(|t| t.trim_matches(['(', '`']).split(" & ").next() == Some("Unknown"));
            unknown && !d.message.contains(" on `None`") && !d.message.contains(", `None`")
        }
        "no-matching-overload" => between(lines, d.start, d.end).is_some_and(|call| by_own_values(&call)),
        _ => false,
    }
}

/// `found` by ty in a file with `text`, without what is not shown. `comments`: whether those
/// for other type checkers count.
pub fn shown(mut found: Vec<Diagnostic>, text: &str, comments: bool) -> Vec<Diagnostic> {
    if found.is_empty() {
        return found;
    }
    let lines: Vec<&str> = text.lines().collect();
    let file = if comments { OfFile::read(text) } else { OfFile::default() };
    found.retain(|d| {
        let answered = || {
            let on = |row: usize| lines.get(row).is_some_and(|l| ignored(l));
            comments && !ABOUT_CODE.contains(&d.code.as_str()) && (file.silences(&d.code) || on(d.start.line) || on(d.end.line))
        };
        !no_mistake(d, &lines) && !answered()
    });
    found
}

/// [`shown`] for findings in many files, read as they are saved.
pub fn shown_in_files(found: Vec<Diagnostic>, comments: bool) -> Vec<Diagnostic> {
    let mut by_file: HashMap<PathBuf, Vec<Diagnostic>> = HashMap::new();
    for d in found {
        by_file.entry(d.file.clone()).or_default().push(d);
    }
    by_file
        .into_iter()
        .flat_map(|(file, found)| match std::fs::read(&file) {
            Ok(b) => shown(found, &String::from_utf8_lossy(&b), comments),
            Err(_) => found,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// docs/testing.md
    #[test]
    #[ignore]
    fn real_code() {
        let path = |name: &str| std::env::var_os(name).map(std::path::PathBuf::from).unwrap_or_else(|| panic!("{name} is not set"));
        let (ty, root) = (path("LITEBRISK_IDE_TEST_TY"), path("LITEBRISK_IDE_TY_BENCH"));
        let python = std::env::var_os("LITEBRISK_IDE_TY_BENCH_PYTHON").map(std::path::PathBuf::from);
        let profile = crate::rules::Profile::default();
        let options = crate::rules::TyOptions::of(&ty, &root, &profile);
        let found = crate::check_types_project(&ty, &root, &root, python.as_deref(), &[], &[], &options.args()).unwrap();
        let (all, shown) = (found.len(), profile.apply(options.shown_in_files(found, true)));
        let mut rules: std::collections::BTreeMap<(String, String), usize> = Default::default();
        for d in &shown {
            *rules.entry((format!("{:?}", d.severity), d.code.clone())).or_default() += 1;
        }
        println!("{all} found, {} shown", shown.len());
        rules.iter().for_each(|((level, code), n)| println!("{level:8} {code:45} {n}"));
    }
    use crate::Severity;

    fn at(code: &str, message: &str, from: (usize, usize), to: (usize, usize)) -> Diagnostic {
        let pos = |(line, col)| Pos { line, col };
        Diagnostic { file: "a.py".into(), code: code.into(), message: message.into(), severity: Severity::Error, start: pos(from), end: pos(to), fix: None, noqa_line: None }
    }

    fn is_shown(code: &str, text: &str) -> bool {
        let last = text.lines().count().max(1) - 1;
        !shown(vec![at(code, "", (last, 0), (last, 1))], text, true).is_empty()
    }

    #[test]
    fn comments_on_a_line() {
        for c in [
            "# type: ignore[attr-defined]",
            "# type:ignore[attr-defined,unused-ignore]",
            "#type: ignore [misc]",
            "# noqa: E501  # type: ignore[x]",
            "# type: ignore[x] # why",
            "# pyright: ignore",
            "# pyright: ignore[reportAny]",
            "# pyright: ignore, see 12",
        ] {
            assert!(!is_shown("missing-attribute", &format!("s = 'тест # x'; a.b  {c}")), "{c}");
            assert!(is_shown("missing-attribute", &format!("a.b  {c}\na.b")), "{c}");
            assert!(is_shown("unresolved-reference", &format!("a.b  {c}")), "{c}");
        }
        for c in ["", "# type: ignored", "# type: int", "# type: ignore[ty:not-callable]", "# type: ignore[]", "# ignore", "# pyright: basic", "'# type: ignore[x]'"] {
            assert!(is_shown("missing-attribute", &format!("a.b  {c}")), "{c}");
        }
        // Either end of a finding over several lines.
        let call = |text: &str| shown(vec![at("invalid-argument-type", "", (1, 0), (3, 1))], text, true).len();
        assert_eq!((call("\nf(  # type: ignore[arg-type]\n  1\n)"), call("\nf(\n  1\n)  # type: ignore[arg-type]"), call("\nf(\n  1  # type: ignore[arg-type]\n)")), (0, 0, 1));
        // A string of several lines ends here.
        assert!(!is_shown("missing-attribute", "x = '''\nit''', a.b  # type: ignore[x]"));
        assert_eq!(shown(vec![at("missing-attribute", "", (0, 0), (0, 1))], "a.b  # pyright: ignore", false).len(), 1);
    }

    #[test]
    fn comments_for_a_file() {
        for c in ["# mypy: ignore-errors", "#mypy:ignore_errors=True", "# mypy: strict, ignore-errors = true", "# mypy: disable-error-code=\"misc, attr-defined\"", "# mypy: disable-error-code=attr-defined", "# pyright: basic, reportAttributeAccessIssue=false"] {
            assert!(!is_shown("missing-attribute", &format!("# -*- coding: utf-8 -*-\n{c}\n\na.b")), "{c}");
        }
        for c in ["# mypy: ignore-errors=False", "# mypy: disable-error-code=\"misc\"", "# pyright: strict", "# pyright: reportAttributeAccessIssue=true", "x = 1  # mypy: ignore-errors", "# mypy: ignore-missing-imports"] {
            assert!(is_shown("missing-attribute", &format!("{c}\n\na.b")), "{c}");
        }
        assert!(is_shown("invalid-syntax", "# mypy: ignore-errors\nx =") && is_shown("not-callable", "# mypy: disable-error-code=attr-defined\nx()"));
    }

    #[test]
    fn no_mistakes() {
        let count = |code: &str, message: &str, text: &str| {
            let end = (text.lines().count() - 1, text.lines().last().unwrap().chars().count());
            shown(vec![at(code, message, (0, 0), end)], text, false).len()
        };
        for t in ["max(d, key=d.get)", "min(self.d.keys(), key=self.d.get)", "sorted(d, key=d.get, reverse=True)", "max(\n    лист,\n    key=лист.get,\n)"] {
            assert_eq!(count("no-matching-overload", "", t), 0, "{t}");
        }
        for t in ["max(d, key=e.get)", "max(d, key=5)", "max(d, key=d.getter)", "f(d, key=d.get)", "max(f(d), key=f(d).get)", "max(d)"] {
            assert_eq!(count("no-matching-overload", "", t), 1, "{t}");
        }
        assert_eq!(count("deprecated", "The overload of `asynccontextmanager` is deprecated: … `-> AsyncIterator[Foo]`", "a"), 0);
        assert_eq!(count("deprecated", "The function `old` is deprecated: use new", "a"), 1);
        for (message, n) in [
            ("Attribute `dropna` is not defined on `ndarray[Unknown, Unknown]` in union `NDFrame | Unknown | ndarray[Unknown, Unknown]`", 0),
            ("Attribute `strip` is not defined on `bool` in union `(bool & ~AlwaysFalsy) | (Unknown & ~AlwaysFalsy)`", 0),
            ("Attribute `strip` is not defined on `None` in union `Unknown | None`", 1),
            ("Attribute `popleft` is not defined on `list[Unknown]` in union `list[Unknown] | deque[Unknown]`", 1),
        ] {
            assert_eq!(count("missing-union-attribute", message, "a"), n, "{message}");
        }
        // A place the text no longer has.
        assert_eq!(shown(vec![at("no-matching-overload", "", (7, 0), (9, 1))], "", true).len(), 1);
    }
}
