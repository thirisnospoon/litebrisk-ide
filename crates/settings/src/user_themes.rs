//! The user's own themes, made from pictures: one small JSON file each in the `themes` folder
//! of the settings folder. A file holds what the theme is mixed from (`themes::picture::Recipe`),
//! not its colors, so a hand-edited or imported file cannot give text that is hard to read.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use themes::picture::Recipe;

/// The folder, also a part of Export Settings (`transfer::PARTS`).
pub const DIR: &str = "themes";
/// The ids of the user's themes begin with this; a built-in one's never does.
const PREFIX: &str = "user-";
/// Longer names are cut.
pub const MAX_NAME: usize = 40;
/// Files past this are not read.
const MAX_THEMES: usize = 200;
const MAX_FILE: u64 = 64 << 10;

/// Whether every theme of the folder has been read.
static LISTED: AtomicBool = AtomicBool::new(false);

fn dir() -> PathBuf {
    platform::dirs::config_dir().join(DIR)
}

pub fn is_user(id: &str) -> bool {
    id.starts_with(PREFIX)
}

/// An id that can only name a file in the folder.
fn valid(id: &str) -> bool {
    is_user(id) && id.len() <= 80 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn file_in(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.json"))
}

fn to_json(name: &str, r: &Recipe) -> Value {
    let hex = |c: &u32| format!("#{c:06x}");
    json!({ "format": 1, "name": name, "light": r.light, "base": hex(&r.base), "accent": r.accent, "colors": r.colors.iter().map(hex).collect::<Vec<_>>() })
}

fn from_json(v: &Value) -> Option<(String, Recipe)> {
    let color = |v: &Value| u32::from_str_radix(v.as_str()?.strip_prefix('#').filter(|h| h.len() == 6)?, 16).ok();
    let colors: Vec<u32> = v.get("colors")?.as_array()?.iter().take(16).filter_map(color).collect();
    let accent = v.get("accent").and_then(Value::as_u64).map_or(0, |a| a as usize);
    let recipe = Recipe { light: v.get("light")?.as_bool()?, base: color(v.get("base")?)?, accent: if accent < colors.len() { accent } else { 0 }, colors };
    Some((clean_name(v.get("name")?.as_str()?)?, recipe))
}

/// A name as it is kept: one line, trimmed and not too long. None for an empty one.
pub fn clean_name(name: &str) -> Option<String> {
    let name: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    (!name.trim().is_empty()).then(|| name.trim().to_string())
}

fn read_in(dir: &Path, id: &str) -> Option<(String, Recipe)> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(file_in(dir, id)).ok()?.take(MAX_FILE).read_to_string(&mut text).ok()?;
    from_json(&serde_json::from_str(&text).ok()?)
}

fn ids_in(dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".json")?.to_string()))
        .filter(|id| valid(id))
        .collect();
    ids.sort_unstable();
    ids.truncate(MAX_THEMES);
    ids
}

/// Makes the theme `id` of the settings known, when it is one of the user's. At the start this
/// reads one file at most; [`list`] reads the rest when themes are chosen from.
pub(crate) fn ensure(id: &str) {
    if valid(id) && themes::find(id).is_none() {
        if let Some((name, recipe)) = read_in(&dir(), id) {
            themes::add(id, &name, &recipe);
        }
    }
}

/// Makes all of the user's themes known, before a list of themes is shown.
pub fn list() {
    if !LISTED.swap(true, Ordering::Relaxed) {
        for id in ids_in(&dir()) {
            ensure(&id);
        }
    }
}

/// Reads the folder again, after an import wrote into it.
pub fn reload() {
    LISTED.store(true, Ordering::Relaxed);
    for id in ids_in(&dir()) {
        if let Some((name, recipe)) = read_in(&dir(), &id) {
            themes::add(&id, &name, &recipe);
        }
    }
}

/// What the user's theme `id` is made of, to change it.
pub fn recipe(id: &str) -> Option<(String, Recipe)> {
    valid(id).then(|| read_in(&dir(), id)).flatten()
}

/// Saves a theme under `id`, or as a new one, and makes it known. Returns its id.
pub fn save(id: Option<&str>, name: &str, recipe: &Recipe) -> std::io::Result<String> {
    list();
    let name = clean_name(name).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "a theme needs a name"))?;
    let id = save_in(&dir(), id, &name, recipe)?;
    themes::add(&id, &name, recipe);
    Ok(id)
}

fn save_in(dir: &Path, id: Option<&str>, name: &str, recipe: &Recipe) -> std::io::Result<String> {
    std::fs::create_dir_all(dir)?;
    let id = id.filter(|id| valid(id)).map_or_else(|| new_id(dir, name), str::to_string);
    let text = serde_json::to_string_pretty(&to_json(name, recipe))?;
    platform::fs::write_atomic(&file_in(dir, &id), text.as_bytes())?;
    Ok(id)
}

/// An id from the name's Latin letters and digits, not taken by a file.
fn new_id(dir: &Path, name: &str) -> String {
    let slug: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let slug = slug.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    let slug = if slug.is_empty() { format!("{PREFIX}theme") } else { format!("{PREFIX}{slug}") };
    let mut id = slug.clone();
    let mut n = 2;
    while file_in(dir, &id).exists() {
        id = format!("{slug}-{n}");
        n += 1;
    }
    id
}

/// Deletes the user's theme `id`.
pub fn remove(id: &str) -> std::io::Result<()> {
    if !valid(id) {
        return Ok(());
    }
    match std::fs::remove_file(file_in(&dir(), id)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => themes::remove(id),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("litebrisk-themes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn sample() -> Recipe {
        Recipe { light: true, base: 0x00ff0a, accent: 1, colors: vec![0x112233, 0xaabbcc] }
    }

    #[test]
    fn saved_and_read_back() {
        let d = temp("saved");
        let id = save_in(&d, None, "Гори & Sea 2", &sample()).unwrap();
        assert_eq!(id, "user-sea-2");
        assert_eq!(read_in(&d, &id), Some(("Гори & Sea 2".into(), sample())));
        // The same name again is another theme; an id given is replaced.
        assert_eq!(save_in(&d, None, "sea 2", &sample()).unwrap(), "user-sea-2-2");
        assert_eq!(save_in(&d, Some(&id), "Renamed", &sample()).unwrap(), id);
        assert_eq!(read_in(&d, &id).unwrap().0, "Renamed");
        assert_eq!(save_in(&d, None, "Ліс", &sample()).unwrap(), "user-theme");
        assert_eq!(ids_in(&d), ["user-sea-2", "user-sea-2-2", "user-theme"]);
        let _ = std::fs::remove_dir_all(&d);
        assert!(ids_in(&d).is_empty());
    }

    #[test]
    fn broken_and_foreign_files_are_skipped() {
        let d = temp("broken");
        std::fs::create_dir_all(&d).unwrap();
        for (name, text) in [
            ("user-a.json", "not json"),
            ("user-b.json", "{}"),
            ("user-c.json", r##"{"name": "C", "light": true, "base": "#12345", "colors": []}"##),
            ("user-d.json", r##"{"name": " \n ", "light": true, "base": "#123456", "colors": []}"##),
            ("dark.json", r##"{"name": "D", "light": true, "base": "#123456", "colors": []}"##),
        ] {
            std::fs::write(d.join(name), text).unwrap();
        }
        assert_eq!(ids_in(&d), ["user-a", "user-b", "user-c", "user-d"]);
        assert!(ids_in(&d).iter().all(|id| read_in(&d, id).is_none()));
        // A wrong accent and wrong colors do not lose the rest.
        std::fs::write(d.join("user-e.json"), r##"{"name": "E", "light": false, "base": "#123456", "accent": 7, "colors": ["#aabbcc", "red", 5]}"##).unwrap();
        assert_eq!(read_in(&d, "user-e").unwrap().1, Recipe { light: false, base: 0x123456, accent: 0, colors: vec![0xaabbcc] });
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ids_name_only_files_of_the_folder() {
        for id in ["user-../x", "user-a/b", "user-a.b", "dark", "user-A", ""] {
            assert!(!valid(id), "{id}");
        }
        assert!(valid("user-sea-2"));
    }

    #[test]
    fn names_are_one_short_line() {
        assert_eq!(clean_name("  My\ttheme \n"), Some("My theme".into()));
        assert_eq!(clean_name(" \n "), None);
        assert_eq!(clean_name(&"я".repeat(100)).unwrap().chars().count(), MAX_NAME);
    }
}
