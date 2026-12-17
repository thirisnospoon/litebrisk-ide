//! Interface translations. Every string shown to the user goes through [`tr`], keyed by its
//! English text, so English needs no catalog and a missing translation falls back to it.
//! Catalogs are gettext `.po` files in `locales/` (Poedit, Weblate and the like edit them),
//! built into the binary. The language is set at start-up and from Settings; text drawn
//! after the change uses it at once.
//!
//! Formatted strings keep their placeholders in the catalog: `tr("Shelved {n} files")`
//! followed by `.replace("{n}", …)` (see [`trf`]), so word order can change per language.

pub mod extract;

use std::collections::HashMap;
use std::sync::RwLock;

/// The languages offered in Settings: code and name in that language.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("zh-CN", "简体中文"),
    ("zh-TW", "繁體中文"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("es", "Español"),
    ("pt-BR", "Português (Brasil)"),
];

/// The catalog of each language besides English.
const CATALOGS: &[(&str, &str)] = &[
    ("zh-CN", include_str!("../locales/zh-CN.po")),
    ("zh-TW", include_str!("../locales/zh-TW.po")),
    ("ja", include_str!("../locales/ja.po")),
    ("ko", include_str!("../locales/ko.po")),
    ("ru", include_str!("../locales/ru.po")),
    ("uk", include_str!("../locales/uk.po")),
    ("de", include_str!("../locales/de.po")),
    ("fr", include_str!("../locales/fr.po")),
    ("es", include_str!("../locales/es.po")),
    ("pt-BR", include_str!("../locales/pt-BR.po")),
];

struct Current {
    code: &'static str,
    map: HashMap<&'static str, &'static str>,
}

static CURRENT: RwLock<Option<Current>> = RwLock::new(None);

/// Switches the interface language; an unknown code (or "en") means English.
pub fn set_language(code: &str) {
    let Some((code, text)) = CATALOGS.iter().find(|(c, _)| c.eq_ignore_ascii_case(code)) else {
        if let Ok(mut c) = CURRENT.write() {
            *c = None;
        }
        return;
    };
    if CURRENT.read().ok().is_some_and(|c| c.as_ref().is_some_and(|c| c.code == *code)) {
        return;
    }
    let map = parse(text).into_iter().filter(|(_, t)| !t.is_empty()).map(|(k, v)| (leak(k), leak(v))).collect();
    if let Ok(mut c) = CURRENT.write() {
        *c = Some(Current { code, map });
    }
}

// Catalog strings live as long as the program: switching back and forth leaks a catalog
// per switch, a few hundred KB at most.
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// The language in use ("en" for English).
pub fn language() -> &'static str {
    CURRENT.read().ok().and_then(|c| c.as_ref().map(|c| c.code)).unwrap_or("en")
}

/// The text in the interface language, or `english` when it has no translation.
pub fn tr(english: &str) -> &str {
    let Ok(c) = CURRENT.read() else { return english };
    match c.as_ref().and_then(|c| c.map.get(english)) {
        Some(t) => t,
        None => english,
    }
}

/// Marks a literal for the catalogs without translating it, for text kept in English (in a
/// table, a constant, a saved value) and passed to [`tr`] where it is shown.
pub const fn mark(english: &'static str) -> &'static str {
    english
}

/// [`tr`] with `{name}` placeholders filled in.
pub fn trf(english: &str, args: &[(&str, &str)]) -> String {
    let mut s = tr(english).to_string();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// The language for a system locale such as `zh_CN.UTF-8` or `zh-Hans-CN`, if offered.
pub fn for_locale(locale: &str) -> Option<&'static str> {
    let l = locale.to_ascii_lowercase().replace('_', "-");
    let lang = l.split(['-', '.', '@']).next().unwrap_or("");
    Some(match lang {
        "zh" if ["tw", "hk", "mo", "hant"].iter().any(|r| l.split(['-', '.']).any(|p| p == *r)) => "zh-TW",
        "zh" => "zh-CN",
        "pt" => "pt-BR",
        "ja" | "ko" | "ru" | "uk" | "de" | "fr" | "es" => LANGUAGES.iter().find(|(c, _)| *c == lang)?.0,
        _ => return None,
    })
}

/// The `msgid` → `msgstr` pairs of a `.po` file (contexts and plurals are not used).
pub fn parse(po: &str) -> Vec<(String, String)> {
    #[derive(PartialEq)]
    enum In {
        None,
        Id,
        Str,
    }
    let mut out = Vec::new();
    let (mut id, mut st, mut state) = (String::new(), String::new(), In::None);
    let mut flush = |id: &mut String, st: &mut String| {
        if !id.is_empty() {
            out.push((std::mem::take(id), std::mem::take(st)));
        } else {
            st.clear();
        }
    };
    for line in po.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("msgid ") {
            flush(&mut id, &mut st);
            id = unquote(rest);
            state = In::Id;
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            st = unquote(rest);
            state = In::Str;
        } else if line.starts_with('"') {
            match state {
                In::Id => id.push_str(&unquote(line)),
                In::Str => st.push_str(&unquote(line)),
                In::None => {}
            }
        }
    }
    flush(&mut id, &mut st);
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s);
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_po() {
        let po = "# comment\nmsgid \"\"\nmsgstr \"Language: zh_CN\\n\"\n\nmsgid \"Save All\"\nmsgstr \"全部保存\"\n\nmsgid \"\"\n\"Two \"\n\"lines\"\nmsgstr \"两\\\"行\\\"\"\n\nmsgid \"Untranslated\"\nmsgstr \"\"\n";
        assert_eq!(
            parse(po),
            [("Save All".into(), "全部保存".into()), ("Two lines".into(), "两\"行\"".into()), ("Untranslated".into(), String::new())]
        );
    }

    #[test]
    fn switches_and_falls_back() {
        set_language("zh-CN");
        assert_eq!(language(), "zh-CN");
        assert_eq!(tr("Settings…"), "设置…");
        assert_eq!(tr("No such text"), "No such text");
        assert_eq!(trf("{n} file(s)", &[("n", "3")]), "3 个文件");
        set_language("en");
        assert_eq!((language(), tr("Settings…")), ("en", "Settings…"));
        assert_eq!(for_locale("zh_CN.UTF-8"), Some("zh-CN"));
        assert_eq!(for_locale("zh-Hant-TW"), Some("zh-TW"));
        assert_eq!(for_locale("pt_BR.UTF-8"), Some("pt-BR"));
        assert_eq!(for_locale("uk-UA"), Some("uk"));
        assert_eq!(for_locale("en_US"), None);
    }

    /// Every catalog has every string of the sources (`cargo xtask i18n` adds new ones).
    #[test]
    fn catalogs_cover_the_sources() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let ids = extract::strings(&root);
        assert!(ids.len() > 300, "found only {} strings", ids.len());
        for (code, text) in CATALOGS {
            let have: std::collections::HashSet<String> = parse(text).into_iter().map(|(id, _)| id).collect();
            let missing: Vec<&String> = ids.iter().filter(|id| !have.contains(*id)).take(10).collect();
            assert!(missing.is_empty(), "{code}.po lacks {missing:?}…: run `cargo xtask i18n`");
        }
    }

    /// Every catalog parses, has no duplicate ids, and keeps each placeholder of the English.
    #[test]
    fn catalogs_are_consistent() {
        for (code, text) in CATALOGS {
            let pairs = parse(text);
            let mut seen = std::collections::HashSet::new();
            for (id, st) in &pairs {
                assert!(seen.insert(id), "{code}: duplicate {id:?}");
                if st.is_empty() {
                    continue;
                }
                let holes = |s: &str| {
                    let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(h, _)| h.to_string())).collect();
                    v.sort();
                    v
                };
                assert_eq!(holes(id), holes(st), "{code}: placeholders differ in {id:?}");
            }
        }
    }
}
