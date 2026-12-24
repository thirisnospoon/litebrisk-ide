//! Interface translations. Every string shown to the user goes through [`tr`], keyed by its
//! English text, so English needs no catalog and a missing translation falls back to it.
//! Catalogs are gettext `.po` files in `locales/` (Poedit, Weblate and the like edit them),
//! built into the binary compressed; only the one in use is unpacked. The language is set at
//! start-up and from Settings; text drawn after the change uses it at once.
//!
//! Formatted strings keep their placeholders in the catalog: `tr("Shelved {n} files")`
//! followed by `.replace("{n}", …)` (see [`trf`]), so word order can change per language.

pub mod extract;
mod po;

pub use po::parse;

use std::collections::HashMap;
use std::io::Read;
use std::sync::{OnceLock, RwLock};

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

// `ENGLISH: &[u8]`, the strings that have a translation, and `CATALOGS: &[(&str, &[u8])]`, each
// language besides English with its texts for them in the same order; deflated (`build.rs`).
include!(concat!(env!("OUT_DIR"), "/catalogs.rs"));

struct Current {
    code: &'static str,
    map: HashMap<&'static str, &'static str>,
}

static CURRENT: RwLock<Option<Current>> = RwLock::new(None);

/// Switches the interface language; an unknown code (or "en") means English.
pub fn set_language(code: &str) {
    let Some((code, packed)) = CATALOGS.iter().find(|(c, _)| c.eq_ignore_ascii_case(code)) else {
        if let Ok(mut c) = CURRENT.write() {
            *c = None;
        }
        return;
    };
    if CURRENT.read().ok().is_some_and(|c| c.as_ref().is_some_and(|c| c.code == *code)) {
        return;
    }
    let map = unpack(packed);
    if let Ok(mut c) = CURRENT.write() {
        *c = Some(Current { code, map });
    }
}

/// The strings of a packed catalog that are translated. They live as long as the program:
/// switching back and forth leaks a catalog per switch, a few hundred KB at most.
fn unpack(packed: &[u8]) -> HashMap<&'static str, &'static str> {
    static IDS: OnceLock<&'static str> = OnceLock::new();
    let ids = IDS.get_or_init(|| inflate(ENGLISH));
    ids.split_terminator('\0').zip(inflate(packed).split_terminator('\0')).filter(|(_, text)| !text.is_empty()).collect()
}

fn inflate(packed: &[u8]) -> &'static str {
    let mut text = String::new();
    // Written by `build.rs` into this binary: it can only be broken if the binary is.
    flate2::read::DeflateDecoder::new(packed).read_to_string(&mut text).expect("a built-in catalog");
    Box::leak(text.into_boxed_str())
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

    /// The `.po` files as they are in the repository.
    fn catalogs() -> Vec<(&'static str, String)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
        let read = |code: &str| std::fs::read_to_string(dir.join(format!("{code}.po"))).unwrap();
        LANGUAGES.iter().filter(|(c, _)| *c != "en").map(|(c, _)| (*c, read(c))).collect()
    }

    /// The built-in catalogs hold every translated string of the `.po` files, for every language.
    #[test]
    fn packed_catalogs_match_the_files() {
        assert_eq!(CATALOGS.len(), LANGUAGES.len() - 1);
        for (code, text) in catalogs() {
            let packed = unpack(CATALOGS.iter().find(|(c, _)| *c == code).unwrap().1);
            let pairs: Vec<_> = parse(&text).into_iter().filter(|(_, st)| !st.is_empty()).collect();
            assert_eq!(packed.len(), pairs.len(), "{code}");
            assert!(pairs.iter().all(|(id, st)| packed.get(id.as_str()) == Some(&st.as_str())), "{code}");
        }
    }

    /// Every catalog has every string of the sources (`cargo xtask i18n` adds new ones).
    #[test]
    fn catalogs_cover_the_sources() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let ids = extract::strings(&root);
        assert!(ids.len() > 300, "found only {} strings", ids.len());
        for (code, text) in catalogs() {
            let have: std::collections::HashSet<String> = parse(&text).into_iter().map(|(id, _)| id).collect();
            let missing: Vec<&String> = ids.iter().filter(|id| !have.contains(*id)).take(10).collect();
            assert!(missing.is_empty(), "{code}.po lacks {missing:?}…: run `cargo xtask i18n`");
        }
    }

    /// Every catalog parses, has no duplicate ids, and keeps each placeholder of the English
    /// (a name in braces; an example of JSON is no placeholder).
    #[test]
    fn catalogs_are_consistent() {
        for (code, text) in catalogs() {
            let pairs = parse(&text);
            let mut seen = std::collections::HashSet::new();
            for (id, st) in &pairs {
                assert!(seen.insert(id), "{code}: duplicate {id:?}");
                if st.is_empty() {
                    continue;
                }
                let holes = |s: &str| {
                    let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(h, _)| h.to_string())).filter(|h| h.chars().all(|c| c.is_alphanumeric() || c == '_')).collect();
                    v.sort();
                    v
                };
                assert_eq!(holes(id), holes(st), "{code}: placeholders differ in {id:?}");
            }
        }
    }
}
