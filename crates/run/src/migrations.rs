//! The migrations of Alembic and Django: which there are, which are applied, and the commands
//! that apply them, roll them back and make new ones. They are read by the project's own
//! Python (`migrations_list.py`), so callers check first that the project is trusted.

use crate::django::{find_manage, SETTINGS_VAR};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const LIST: &str = include_str!("migrations_list.py");
const MARK: &str = "\u{2}litebrisk-migrations:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tool {
    /// With its `alembic.ini`.
    Alembic(PathBuf),
    /// With `manage.py` and the settings module it names.
    Django(PathBuf, Option<String>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Migration {
    /// What commands call it: a revision, or `app.name`.
    pub id: String,
    /// The app; empty for Alembic.
    pub group: String,
    pub name: String,
    pub parents: Vec<String>,
    pub file: Option<PathBuf>,
    /// Nothing comes after it.
    pub head: bool,
    /// None when the database could not be asked.
    pub applied: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Migrations {
    /// The last one first.
    pub list: Vec<Migration>,
    /// Why it is not known what is applied.
    pub error: Option<String>,
}

/// `alembic.ini` in the project's folder or one of its folders, and its `manage.py`.
pub fn find(root: &Path) -> Vec<Tool> {
    let ini = |dir: &Path| Some(dir.join("alembic.ini")).filter(|p| p.is_file());
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    let mut v: Vec<Tool> = ini(root).into_iter().chain(dirs.iter().filter_map(|d| ini(d))).map(Tool::Alembic).collect();
    v.extend(find_manage(root).map(|(m, s)| Tool::Django(m, s)));
    v
}

/// What makes a program find itself in the tool's folder.
fn file(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

impl Tool {
    pub fn title(&self) -> &'static str {
        match self {
            Tool::Alembic(_) => "Alembic",
            Tool::Django(..) => "Django",
        }
    }

    /// Where its commands run.
    pub fn dir(&self) -> PathBuf {
        let (Tool::Alembic(p) | Tool::Django(p, _)) = self;
        p.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    pub fn env(&self) -> Option<(String, String)> {
        match self {
            Tool::Django(_, Some(s)) => Some((SETTINGS_VAR.into(), s.clone())),
            _ => None,
        }
    }

    /// The arguments of Python for a command of the tool.
    pub fn args(&self, rest: &[&str]) -> Vec<String> {
        let own = match self {
            Tool::Alembic(p) => vec!["-m".to_string(), "alembic".into(), "-c".into(), file(p)],
            Tool::Django(p, _) => vec![file(p)],
        };
        own.into_iter().chain(rest.iter().map(|s| s.to_string())).collect()
    }

    /// The arguments of Python and an environment variable to list the migrations with.
    pub fn list_args(&self) -> (Vec<String>, Option<(String, String)>) {
        match self {
            Tool::Alembic(p) => (vec!["-X".into(), "utf8".into(), "-c".into(), LIST.into()], Some(("LITEBRISK_ALEMBIC_INI".into(), file(p)))),
            Tool::Django(..) => (["-X", "utf8"].map(String::from).into_iter().chain(self.args(&["shell", "-c", LIST])).collect(), None),
        }
    }

    /// Applies everything up to `to`; None: all there is.
    pub fn upgrade(&self, to: Option<&Migration>) -> Vec<String> {
        match (self, to) {
            (Tool::Alembic(_), to) => self.args(&["upgrade", to.map_or("heads", |m| &m.id)]),
            (Tool::Django(..), Some(m)) => self.args(&["migrate", &m.group, &m.name]),
            (Tool::Django(..), None) => self.args(&["migrate"]),
        }
    }

    /// Rolls back what was applied after `to`, which stays; None: everything (of its app).
    pub fn downgrade(&self, to: Option<&Migration>, group: &str) -> Vec<String> {
        match (self, to) {
            (Tool::Alembic(_), to) => self.args(&["downgrade", to.map_or("base", |m| &m.id)]),
            (Tool::Django(..), Some(m)) => self.args(&["migrate", &m.group, &m.name]),
            (Tool::Django(..), None) => self.args(&["migrate", group, "zero"]),
        }
    }

    /// Makes a new one. `auto`: out of the difference between the models and the database;
    /// Django always does so, unless it is to be an empty one.
    pub fn create(&self, group: &str, message: &str, auto: bool) -> Vec<String> {
        match self {
            Tool::Alembic(_) => {
                let mut v = vec!["revision"];
                if auto {
                    v.push("--autogenerate");
                }
                v.extend(["-m", message]);
                self.args(&v)
            }
            Tool::Django(..) => {
                let name: String = message.trim().chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect::<String>().to_lowercase();
                let mut v = vec!["makemigrations"];
                if !group.is_empty() {
                    v.push(group);
                }
                if !auto {
                    v.push("--empty");
                }
                if !name.is_empty() {
                    v.extend(["-n", &name]);
                }
                self.args(&v)
            }
        }
    }

    /// The commands that print the SQL of going to `to` without running it, or why there are
    /// none.
    pub fn sql(&self, all: &Migrations, to: Option<&Migration>, back: bool) -> Result<Vec<Vec<String>>, String> {
        if all.error.is_some() {
            return Err("It is not known which migrations are applied".into());
        }
        match self {
            Tool::Alembic(_) => {
                let current: Vec<&str> = all.current().map(|m| m.id.as_str()).collect();
                let from = match current.as_slice() {
                    [] => None,
                    [one] => Some(*one),
                    _ => return Err("The database is at several heads: Alembic cannot print one script for them".into()),
                };
                let to = to.map_or(if back { "base" } else { "heads" }, |m| &m.id);
                let range = from.map_or(to.to_string(), |f| format!("{f}:{to}"));
                Ok(vec![self.args(&[if back { "downgrade" } else { "upgrade" }, &range, "--sql"])])
            }
            Tool::Django(..) => {
                let steps = if back { all.to_roll_back(to) } else { all.to_apply(to) };
                let one = |m: &&Migration| {
                    let mut v = vec!["sqlmigrate", m.group.as_str(), m.name.as_str()];
                    if back {
                        v.push("--backwards");
                    }
                    self.args(&v)
                };
                Ok(steps.iter().map(one).collect())
            }
        }
    }
}

impl Migrations {
    /// Reads what `migrations_list.py` printed.
    pub fn parse(output: &str) -> Result<Migrations, String> {
        let json = output.lines().rev().find_map(|l| l.strip_prefix(MARK)).ok_or("The migrations could not be listed")?;
        let v: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let texts = |v: &Value| v.as_array().into_iter().flatten().map(text).collect::<Vec<_>>();
        let error = v["error"].as_str().map(str::to_string);
        let mut list: Vec<Migration> = v["migrations"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| Migration {
                id: text(&m["id"]),
                group: text(&m["group"]),
                name: text(&m["name"]),
                parents: texts(&m["parents"]),
                file: m["file"].as_str().map(PathBuf::from),
                head: m["head"].as_bool().unwrap_or(false),
                applied: None,
            })
            .collect();
        if error.is_none() {
            // Alembic keeps only the last ones: what is before them is applied too. Django keeps
            // all, where a later one may be applied without an earlier one.
            let django = list.iter().any(|m| !m.group.is_empty());
            let parents: HashMap<&str, &Vec<String>> = list.iter().map(|m| (m.id.as_str(), &m.parents)).collect();
            let mut applied = HashSet::new();
            let mut next = texts(&v["current"]);
            while let Some(id) = next.pop() {
                if let Some(p) = parents.get(id.as_str()).filter(|_| !django && !applied.contains(&id)) {
                    next.extend(p.iter().cloned());
                }
                applied.insert(id);
            }
            list.iter_mut().for_each(|m| m.applied = Some(applied.contains(&m.id)));
        }
        Ok(Migrations { list, error })
    }

    fn get(&self, id: &str) -> Option<&Migration> {
        self.list.iter().find(|m| m.id == id)
    }

    /// The applied ones that no applied one follows.
    fn current(&self) -> impl Iterator<Item = &Migration> {
        self.list.iter().filter(|m| m.applied == Some(true) && !self.list.iter().any(|n| n.applied == Some(true) && n.parents.contains(&m.id)))
    }

    /// The heads of each app (or of all, for Alembic) where there is more than one.
    pub fn several_heads(&self) -> Vec<&Migration> {
        let own = |m: &&Migration| m.head && self.list.iter().filter(|n| n.head && n.group == m.group).count() > 1;
        self.list.iter().filter(own).collect()
    }

    /// `m` and everything it needs.
    fn before(&self, m: &Migration) -> HashSet<&str> {
        let mut out = HashSet::new();
        let mut next = vec![m.id.as_str()];
        while let Some(m) = next.pop().and_then(|id| self.get(id)) {
            if out.insert(m.id.as_str()) {
                next.extend(m.parents.iter().map(String::as_str));
            }
        }
        out
    }

    /// What applying up to `to` applies, in that order.
    pub fn to_apply(&self, to: Option<&Migration>) -> Vec<&Migration> {
        let needed = to.map(|m| self.before(m));
        self.list.iter().rev().filter(|m| m.applied == Some(false) && needed.as_ref().is_none_or(|n| n.contains(m.id.as_str()))).collect()
    }

    /// What rolling back to `to` undoes, in that order: the applied ones that need one of the
    /// same app after it.
    pub fn to_roll_back(&self, to: Option<&Migration>) -> Vec<&Migration> {
        let Some(to) = to else { return self.list.iter().filter(|m| m.applied == Some(true)).collect() };
        let kept = self.before(to);
        let after = |m: &Migration| m.group == to.group && !kept.contains(m.id.as_str());
        let undone = |m: &&Migration| {
            let needs = self.before(m);
            m.applied == Some(true) && self.list.iter().any(|x| after(x) && needs.contains(x.id.as_str()) && self.before(x).contains(to.id.as_str()))
        };
        self.list.iter().filter(undone).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Migrations {
        Migrations::parse(&format!("noise\r\n\n{MARK}{}\nlater", json.replace('\n', ""))).unwrap()
    }

    fn ids(v: Vec<&Migration>) -> Vec<&str> {
        v.into_iter().map(|m| m.id.as_str()).collect()
    }

    const TREE: &str = r#"{"migrations": [
        {"id":"e","name":"Ж","parents":["c"],"file":"/x/e.py","head":true}, {"id":"d","name":"","parents":["c"],"file":null,"head":true},
        {"id":"c","name":"","parents":["b"],"head":false}, {"id":"b","name":"","parents":["a"],"head":false}, {"id":"a","name":"first","parents":[],"head":false}],
        "current": ["b"], "error": null}"#;

    #[test]
    fn alembic_chain() {
        let m = parse(TREE);
        assert_eq!(ids(m.list.iter().filter(|m| m.applied == Some(true)).collect()), ["b", "a"]);
        assert_eq!(ids(m.several_heads()), ["e", "d"]);
        assert_eq!(ids(m.to_apply(m.get("d"))), ["c", "d"]);
        assert_eq!(ids(m.to_apply(None)), ["c", "d", "e"]);
        assert_eq!(ids(m.to_roll_back(m.get("a"))), ["b"]);
        let t = Tool::Alembic("/p/alembic.ini".into());
        assert_eq!(t.sql(&m, m.get("d"), false).unwrap()[0].join(" "), "-m alembic -c alembic.ini upgrade b:d --sql");
        assert_eq!(t.sql(&m, None, true).unwrap()[0].join(" "), "-m alembic -c alembic.ini downgrade b:base --sql");
        assert_eq!(t.create("", "add x; y", true)[4..], ["revision", "--autogenerate", "-m", "add x; y"]);
        assert_eq!(t.upgrade(None)[4..], ["upgrade", "heads"]);
    }

    #[test]
    fn django_apps() {
        let m = parse(
            r#"{"migrations": [{"id":"shop.0002_b","group":"shop","name":"0002_b","parents":["shop.0001_a"],"head":true}, {"id":"blog.0001_x","group":"blog","name":"0001_x","parents":["shop.0001_a"],"head":true},
            {"id":"shop.0001_a","group":"shop","name":"0001_a","parents":[],"head":false}], "current": ["shop.0001_a","shop.0002_b"], "error": null}"#,
        );
        // One head in each app is as it should be.
        assert!(m.several_heads().is_empty());
        let t = Tool::Django("/p/manage.py".into(), Some("s".into()));
        let first = m.get("shop.0001_a");
        assert_eq!(ids(m.to_roll_back(first)), ["shop.0002_b"]);
        assert_eq!(t.sql(&m, first, true).unwrap(), [["manage.py", "sqlmigrate", "shop", "0002_b", "--backwards"]]);
        assert_eq!(t.downgrade(None, "shop"), ["manage.py", "migrate", "shop", "zero"]);
        assert_eq!(t.create("shop", "Add Price!", false), ["manage.py", "makemigrations", "shop", "--empty", "-n", "add_price_"]);
        assert_eq!(ids(m.to_apply(None)), ["blog.0001_x"]);
    }

    #[test]
    fn an_unknown_state() {
        let m = parse(r#"{"migrations": [{"id":"a","name":"","parents":[],"head":true}], "current": [], "error": "OperationalError: no"}"#);
        assert_eq!(m.list[0].applied, None);
        assert!(Tool::Alembic("alembic.ini".into()).sql(&m, None, false).is_err());
        assert!(Migrations::parse("Traceback…").is_err());
    }

    #[test]
    fn finds_the_tools() {
        let dir = std::env::temp_dir().join(format!("litebrisk-migrations-Ж-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("back")).unwrap();
        assert_eq!(find(&dir), []);
        std::fs::write(dir.join("back/alembic.ini"), "[alembic]").unwrap();
        std::fs::write(dir.join("manage.py"), "import django\nos.environ.setdefault('DJANGO_SETTINGS_MODULE', 'a.b')").unwrap();
        assert_eq!(find(&dir), [Tool::Alembic(dir.join("back/alembic.ini")), Tool::Django(dir.join("manage.py"), Some("a.b".into()))]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
