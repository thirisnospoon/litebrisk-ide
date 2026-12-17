//! The strings to translate, read from the sources, and the `.po` files built from them
//! (`cargo xtask i18n` writes them; a test checks that every catalog has every string).
//!
//! A string is translatable when the code passes it as a literal to `tr`, `trf` or `mark`, or it is
//! an action's title or group in `crates/keymap/src/action.rs` (those go through `tr` at run
//! time).

use std::path::{Path, PathBuf};

/// The literals given to `tr(`, `trf(` and `mark(` in one source file, in order.
pub fn calls(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for name in ["tr(", "trf(", "mark("] {
        let mut from = 0;
        while let Some(i) = src[from..].find(name) {
            let at = from + i;
            from = at + name.len();
            // A whole name: `i18n::tr(` or ` tr(`, not `attr(` or `str(`.
            if src[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            // Through a path only as `i18n::tr(`, not `budget_probe::mark(`.
            if src[..at].ends_with("::") && !src[..at].ends_with("i18n::") {
                continue;
            }
            let rest = src[from..].trim_start();
            if let Some(s) = literal(rest) {
                out.push((at, s));
            }
        }
    }
    out.sort_by_key(|(at, _)| *at);
    out.into_iter().map(|(_, s)| s).collect()
}

/// The titles and groups of `action.rs` (`Name => "Title", "Group";`).
pub fn actions(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in src.lines() {
        let Some((_, rest)) = line.split_once("=> ") else { continue };
        let Some(title) = literal(rest) else { continue };
        let Some(after) = rest.get(quoted_len(rest)..).and_then(|r| r.trim_start().strip_prefix(',')) else { continue };
        let Some(group) = literal(after.trim_start()) else { continue };
        if after.trim_end().ends_with(';') {
            out.push(title);
            out.push(group);
        }
    }
    out
}

/// A string literal at the start of `s` ("…" with Rust escapes), unescaped.
fn literal(s: &str) -> Option<String> {
    let body = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                '\n' | '\r' => {
                    // A line continuation skips the next line's indent.
                    while chars.clone().next().is_some_and(char::is_whitespace) {
                        chars.next();
                    }
                }
                o => out.push(o),
            },
            c => out.push(c),
        }
    }
    None
}

/// The length in bytes of the literal at the start of `s`, quotes included.
fn quoted_len(s: &str) -> usize {
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => return i + 1,
            _ => escaped = false,
        }
    }
    s.len()
}

/// Every translatable string of the repository at `root`, each once, in a stable order
/// (action titles first, then the crates' files by path).
pub fn strings(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |s: String| {
        if !s.is_empty() && seen.insert(s.clone()) {
            out.push(s);
        }
    };
    if let Ok(src) = std::fs::read_to_string(root.join("crates/keymap/src/action.rs")) {
        actions(&src).into_iter().for_each(&mut add);
    }
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files);
    files.sort();
    for f in files {
        if let Ok(src) = std::fs::read_to_string(&f) {
            calls(&src).into_iter().for_each(&mut add);
        }
    }
    out
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name();
        if p.is_dir() {
            // The i18n crate itself only has examples of calls.
            if name != "target" && name != "i18n" {
                rust_files(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// A `.po` file with `ids` in order: the translations of `old` kept, new ids untranslated,
/// ids no longer used dropped. `old`'s comment lines and header entry are kept.
pub fn catalog(old: &str, ids: &[String]) -> String {
    let have: std::collections::HashMap<String, String> = super::parse(old).into_iter().collect();
    let mut out = String::new();
    // The header: comments and the entry with the empty msgid, up to the first real entry.
    for line in old.lines() {
        if line.starts_with("msgid \"") && line != "msgid \"\"" {
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    for id in ids {
        out.push_str(&format!("\nmsgid {}\nmsgstr {}\n", quote(id), quote(have.get(id).map(String::as_str).unwrap_or(""))));
    }
    out
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_calls_and_actions() {
        let src = r#"let a = tr("Save All"); let b = i18n::trf("{n} file(s)", &[]); attr("x"); str("y"); tr(name); probe::mark("id");
            let c = tr("Say \"hi\"\n");"#;
        assert_eq!(calls(src), ["Save All", "{n} file(s)", "Say \"hi\"\n"]);
        let acts = "    SaveAll => \"Save All\", \"File\";\n    X => other(),\n";
        assert_eq!(actions(acts), ["Save All", "File"]);
    }

    #[test]
    fn merges_catalogs() {
        let old = "# zh\nmsgid \"\"\nmsgstr \"Language: zh_CN\\n\"\n\nmsgid \"Gone\"\nmsgstr \"走了\"\n\nmsgid \"Save All\"\nmsgstr \"全部保存\"\n";
        let new = catalog(old, &["Save All".into(), "New".into()]);
        assert_eq!(new, "# zh\nmsgid \"\"\nmsgstr \"Language: zh_CN\\n\"\n\nmsgid \"Save All\"\nmsgstr \"全部保存\"\n\nmsgid \"New\"\nmsgstr \"\"\n");
    }
}
