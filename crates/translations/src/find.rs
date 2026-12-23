//! The files of one set of texts: the same name with another language in it, or the same place
//! under another language's folder.

use crate::Format;
use std::path::{Path, PathBuf};

const MAX_FILES: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    /// As the file or its folder has it: `en`, `pt_BR`. Empty: the file for all languages
    /// that have none of their own (`messages.properties`).
    pub language: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Set {
    pub format: Format,
    /// By language.
    pub files: Vec<Member>,
}

impl Set {
    /// The language the others are translated from: English if it is there.
    pub fn reference(&self) -> usize {
        let at = |f: &dyn Fn(&str) -> bool| self.files.iter().position(|m| f(&m.language));
        at(&|l| l.is_empty()).or_else(|| at(&|l| l == "en")).or_else(|| at(&|l| l.starts_with("en"))).unwrap_or(0)
    }
}

/// ISO 639-1, and the longer codes met in projects.
const LANGUAGES: &str = " aa ab af ak am an ar as av ay az ba be bg bh bi bm bn bo br bs ca ce ch co cr cs cu cv cy da de dv dz ee el en eo es et eu fa ff fi fj fo fr fy ga gd gl gn gu gv ha he hi ho hr ht hu hy hz ia id ie ig ii ik io is it iu ja jv ka kg ki kj kk kl km kn ko kr ks ku kv kw ky la lb lg li ln lo lt lu lv mg mh mi mk ml mn mr ms mt my na nb nd ne ng nl nn no nr nv ny oc oj om or os pa pi pl ps pt qu rm rn ro ru rw sa sc sd se sg si sk sl sm sn so sq sr ss st su sv sw ta te tg th ti tk tl tn to tr ts tt tw ty ug uk ur uz ve vi vo wa wo xh yi yo za zh zu ast ckb dsb fil hsb kab kmr nds gsw ";

fn is_language(s: &str) -> bool {
    let mut parts = s.split(['-', '_', '@']);
    let first = parts.next().unwrap_or("");
    let known = (2..=3).contains(&first.len()) && LANGUAGES.contains(&format!(" {} ", first.to_ascii_lowercase()));
    // `pt_BR`, `zh-Hans`, `es-419`, `sr@latin`.
    known && parts.clone().count() <= 2 && parts.all(|p| (2..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()) && is_region(p))
}

fn is_region(p: &str) -> bool {
    p.len() == 2 && p.chars().all(|c| c.is_ascii_alphabetic())
        || p.len() == 3 && p.chars().all(|c| c.is_ascii_digit())
        || ["hans", "hant", "latn", "cyrl", "latin", "cyrillic", "valencia"].contains(&p.to_ascii_lowercase().as_str())
}

fn format(path: &Path) -> Option<Format> {
    Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "po" => Format::Po,
        "json" | "json5" | "jsonc" => Format::Json,
        "arb" => Format::Arb,
        "ts" | "js" | "mjs" | "cjs" => Format::Script,
        "yml" | "yaml" => Format::Yaml,
        "properties" => Format::Properties,
        _ => return None,
    })
}

/// The language in a file's name without its extension, with what is before and after it:
/// `app_pt_BR` → (`app_`, `pt_BR`, ``).
fn in_name(stem: &str) -> Option<(&str, &str, &str)> {
    if is_language(stem) {
        return Some(("", stem, ""));
    }
    // The longest one at the end, then at the start.
    let cuts = || stem.match_indices(['_', '-', '.']).map(|(i, _)| i);
    if let Some(i) = cuts().find(|&i| is_language(&stem[i + 1..])) {
        return Some((&stem[..=i], &stem[i + 1..], ""));
    }
    cuts().rev().find(|&i| is_language(&stem[..i])).map(|i| ("", &stem[..i], &stem[i..]))
}

/// Folders that translations are kept in.
fn is_locale_folder(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["locale", "locales", "lang", "langs", "language", "languages", "i18n", "l10n", "translation", "translations", "intl", "messages", "_locales", "lc_messages"]
        .contains(&n.as_str())
}

/// The set a file belongs to. Reads folders, no files. A file alone in a folder that is not
/// one of translations is none: `it.json` may be anything.
pub fn find(path: &Path) -> Option<Set> {
    let format = format(path)?;
    let folder = path.parent()?;
    let name = path.file_name()?.to_str()?;
    let (stem, extension) = name.rsplit_once('.')?;
    let known = path.ancestors().skip(1).take(4).filter_map(|a| a.file_name()).any(|n| is_locale_folder(&n.to_string_lossy()));
    let list = |dir: &Path| -> Vec<(String, PathBuf)> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten().take(5000);
        entries.filter_map(|e| Some((e.file_name().to_str()?.to_string(), e.path()))).collect()
    };
    let mut files = Vec::new();
    // Java's file for every other language has no language in its name.
    let base = format == Format::Properties && in_name(stem).is_none_or(|(b, ..)| b.is_empty());
    if let Some((before, _, after)) = in_name(stem).or(base.then_some((stem, "", ""))) {
        let before = if base { format!("{stem}_") } else { before.to_string() };
        for (n, p) in list(folder) {
            let Some(s) = n.strip_suffix(extension).and_then(|s| s.strip_suffix('.')) else { continue };
            let language = s.strip_prefix(before.as_str()).and_then(|s| s.strip_suffix(after)).filter(|l| is_language(l));
            // `en-legal` next to `en` with nothing before them is another set.
            if let Some(l) = language {
                files.push(Member { language: l.to_string(), path: p });
            } else if format == Format::Properties && !before.is_empty() && s == before.trim_end_matches(['_', '-', '.']) {
                files.push(Member { language: String::new(), path: p });
            }
        }
    } else {
        let at = path.ancestors().skip(1).take(4).find(|a| a.file_name().and_then(|n| n.to_str()).is_some_and(is_language))?;
        let rest = path.strip_prefix(at).ok()?;
        for (n, p) in list(at.parent()?) {
            if is_language(&n) && p.join(rest).is_file() {
                files.push(Member { language: n, path: p.join(rest) });
            }
        }
    }
    let enough = match format {
        // Nothing else has these.
        Format::Po | Format::Arb => !files.is_empty(),
        Format::Script => known && files.len() > 1,
        _ => files.len() > 1 || known && !files.is_empty(),
    };
    if !enough || !files.iter().any(|m| m.path == path) {
        return None;
    }
    files.sort_by(|a, b| a.language.cmp(&b.language));
    // The opened file is always among those kept.
    if files.len() > MAX_FILES {
        let own = files.iter().position(|m| m.path == path).unwrap_or(0);
        if own >= MAX_FILES {
            files.swap(own, MAX_FILES - 1);
        }
        files.truncate(MAX_FILES);
    }
    Some(Set { format, files })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages() {
        for l in ["en", "pt_BR", "pt-br", "zh-Hans", "zh_Hant_TW", "es-419", "sr@latin", "EN"] {
            assert!(is_language(l), "{l}");
        }
        for l in ["", "xx", "english", "en_", "db", "js", "en_config", "id_rsa", "app"] {
            assert!(!is_language(l), "{l}");
        }
        assert_eq!(in_name("app_pt_BR"), Some(("app_", "pt_BR", "")));
        assert_eq!(in_name("messages.en"), Some(("messages.", "en", "")));
        assert_eq!(in_name("en.common"), Some(("", "en", ".common")));
        assert_eq!(in_name("package"), None);
    }

    #[test]
    fn sets() {
        let d = std::env::temp_dir().join(format!("litebrisk-translations-{}-мова", std::process::id()));
        let touch = |p: &str| {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "").unwrap();
            p
        };
        let of = |p: &Path| find(p).map(|s| s.files.iter().map(|m| m.language.clone()).collect::<Vec<_>>());
        let uk = touch("locale/uk/LC_MESSAGES/django.po");
        touch("locale/pl/LC_MESSAGES/django.po");
        touch("locale/pl/LC_MESSAGES/other.po");
        std::fs::create_dir_all(d.join("locale/de")).unwrap();
        assert_eq!(of(&uk), Some(vec!["pl".into(), "uk".into()]));
        let base = touch("res/messages.properties");
        let de = touch("res/messages_de.properties");
        touch("res/messages_en_US.properties");
        touch("res/other_de.properties");
        assert_eq!(of(&base), Some(vec!["".into(), "de".into(), "en_US".into()]));
        assert_eq!(of(&de), of(&base));
        assert_eq!(find(&de).unwrap().reference(), 0);
        let en = touch("src/locales/en.json");
        assert_eq!(of(&en), Some(vec!["en".into()]), "in a folder of translations one is enough");
        touch("src/locales/fr.json");
        touch("src/locales/package.json");
        assert_eq!(of(&en), Some(vec!["en".into(), "fr".into()]));
        let nested = touch("web/fr/common.json");
        touch("web/en/common.json");
        assert_eq!(of(&nested), Some(vec!["en".into(), "fr".into()]));
        assert_eq!(of(&touch("src/it.json")), None);
        assert_eq!(of(&touch("src/package.json")), None);
        assert_eq!(of(&touch("one/app.properties")), None);
        touch("lib/de/a.ts");
        assert_eq!(of(&touch("lib/en/a.ts")), None, "scripts only in folders of translations");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
