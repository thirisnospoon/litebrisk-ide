//! The color of a project's badge: one of a few, picked by the user or else by the project's
//! path, so it is the same in every window and after a restart. The picked ones are the
//! user's, not the project's: they are kept in the settings folder (`projectColors.json`, a
//! map from the project's path to the color's name).

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};

/// Each color's name in the file and its label (to translate); `Theme::project` paints them.
pub const COLORS: [(&str, &str); crate::theme::PROJECT_COLORS.len()] = [
    ("blue", i18n::mark("Blue")),
    ("teal", i18n::mark("Teal")),
    ("green", i18n::mark("Green")),
    ("olive", i18n::mark("Olive")),
    ("orange", i18n::mark("Orange")),
    ("red", i18n::mark("Red")),
    ("pink", i18n::mark("Pink")),
    ("purple", i18n::mark("Purple")),
];

/// The colors the user picked: an index into [`COLORS`] by the project's hash.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked(HashMap<u64, usize>);

impl Picked {
    pub fn load(file: &Path) -> std::io::Result<Self> {
        let map = read(file)?;
        let picked = map.iter().filter_map(|(path, name)| {
            let i = COLORS.iter().position(|(n, _)| Some(*n) == name.as_str())?;
            Some((platform::dirs::project_hash(Path::new(path)), i))
        });
        Ok(Picked(picked.collect()))
    }

    pub fn get(&self, root: &Path) -> Option<usize> {
        self.0.get(&platform::dirs::project_hash(root)).copied()
    }

    pub fn set(&mut self, root: &Path, color: Option<usize>) {
        let key = platform::dirs::project_hash(root);
        match color {
            Some(c) => self.0.insert(key, c),
            None => self.0.remove(&key),
        };
    }

    /// The project's color: the picked one, else its own.
    pub fn color(&self, root: &Path) -> usize {
        self.get(root).unwrap_or_else(|| (platform::dirs::project_hash(root) % COLORS.len() as u64) as usize)
    }
}

pub fn file() -> PathBuf {
    platform::dirs::config_dir().join("projectColors.json")
}

/// Keeps `color` for the project at `root` in `file` (`None`: its own again). The file is read
/// again first: other windows write it too.
pub fn save(file: &Path, root: &Path, color: Option<usize>) -> std::io::Result<()> {
    let mut map = read(file)?;
    let key = platform::dirs::project_hash(root);
    map.retain(|path, _| platform::dirs::project_hash(Path::new(path)) != key);
    if let Some(c) = color {
        map.insert(root.to_string_lossy().into_owned(), COLORS[c].0.into());
    }
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d)?;
    }
    platform::fs::write_atomic(file, serde_json::to_string_pretty(&map)?.as_bytes())
}

/// A missing file is an empty map; a broken one is an error, so it is never written over.
fn read(file: &Path) -> std::io::Result<Map<String, Value>> {
    match std::fs::read(file) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| Error::new(ErrorKind::InvalidData, format!("{}: {e}", file.display()))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(e),
    }
}

/// The badge's letters.
pub fn letters(project: &str) -> String {
    project.chars().take(2).collect::<String>().to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("litebrisk-colors-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("projectColors.json")
    }

    #[test]
    fn a_project_keeps_its_own_color() {
        let none = Picked::default();
        // Fixed values: another version must not repaint everyone's projects.
        assert_eq!(["/work/api", "/work/site", "/work/shop"].map(|p| none.color(Path::new(p))), [4, 7, 0]);
        assert_eq!(none.color(Path::new("/work/api/")), 4, "another spelling of the path");
        let used: std::collections::HashSet<usize> = (0..200).map(|i| none.color(&PathBuf::from(format!("/work/p{i}")))).collect();
        assert_eq!(used.len(), COLORS.len(), "every color is some project's");
    }

    #[test]
    fn a_picked_color_is_kept_and_reset() {
        let f = temp("picked");
        let (api, site) = (Path::new("/work/api"), Path::new("/work/site"));
        assert_eq!(Picked::load(&f).unwrap(), Picked::default());
        save(&f, api, Some(3)).unwrap();
        save(&f, site, Some(5)).unwrap();
        // Another spelling of the path is the same project.
        save(&f, Path::new("/work/api/"), Some(4)).unwrap();
        let p = Picked::load(&f).unwrap();
        assert_eq!((p.get(api), p.get(site)), (Some(4), Some(5)));
        assert_eq!(read(&f).unwrap().len(), 2);
        save(&f, api, None).unwrap();
        let p = Picked::load(&f).unwrap();
        assert_eq!((p.get(api), p.color(api)), (None, Picked::default().color(api)));
        let _ = std::fs::remove_dir_all(f.parent().unwrap());
    }

    #[test]
    fn a_broken_file_is_not_overwritten_and_an_unknown_color_is_kept() {
        let f = temp("broken");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, r#"{"/work/api": "ultraviolet"}"#).unwrap();
        assert_eq!(Picked::load(&f).unwrap(), Picked::default());
        save(&f, Path::new("/work/site"), Some(0)).unwrap();
        assert_eq!(read(&f).unwrap()["/work/api"], "ultraviolet");
        std::fs::write(&f, "{").unwrap();
        assert!(Picked::load(&f).is_err());
        assert!(save(&f, Path::new("/work/site"), Some(0)).is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{");
        let _ = std::fs::remove_dir_all(f.parent().unwrap());
    }

    #[test]
    fn letters_of_the_name() {
        assert_eq!([letters("litebrisk"), letters("ß"), letters("проєкт"), letters("")], ["LI", "SS", "ПР", ""]);
    }
}
