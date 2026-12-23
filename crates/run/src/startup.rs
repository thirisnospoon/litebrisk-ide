//! Startup Tasks: the run configurations that start when the project opens. Those of shared
//! configurations ("Store as project file") are kept in the project
//! (`.litebrisk-ide/startup.json`), the rest in its state folder. A list that came with the
//! project's files waits for the user's word: its tasks start only once they are approved.

use crate::RunFile;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE: &str = "startup.json";
/// A restart takes seconds: an older note about it is from one that never came back.
const RESTART: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Task {
    pub name: String,
    /// The user has not said yet whether it may start here.
    pub ask: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Shared {
    configurations: Vec<String>,
}

/// What is known only on this computer.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Local {
    configurations: Vec<String>,
    /// Shared ones the user agreed to, and those never to ask about again.
    approved: Vec<String>,
    refused: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart: Option<Restart>,
}

/// The IDE restarts itself: the tasks that ran at that moment.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Restart {
    /// Seconds since 1970.
    at: u64,
    running: Vec<String>,
}

fn shared_file(root: &Path) -> PathBuf {
    root.join(project::FOLDER).join(FILE)
}

/// None: there is no such file, or it is broken.
fn read<T: for<'a> Deserialize<'a>>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).map_err(|e| eprintln!("litebrisk: {} is not valid ({e})", path.display())).ok()
}

fn read_local(root: &Path) -> Local {
    read(&project::state_file(root, FILE)).unwrap_or_default()
}

fn write_local(root: &Path, l: &Local) -> std::io::Result<()> {
    project::create_state_dir(root)?;
    platform::fs::write_atomic(&project::state_file(root, FILE), serde_json::to_string_pretty(l)?.as_bytes())
}

/// The names in the startup list of the `.idea` folder.
fn idea(root: &Path) -> Vec<String> {
    let names = |file: &str, component: &str| -> Vec<String> {
        let Ok(xml) = std::fs::read_to_string(root.join(".idea").join(file)) else { return Vec::new() };
        let Ok(doc) = roxmltree::Document::parse(&xml) else { return Vec::new() };
        let list = doc.descendants().find(|n| n.has_tag_name("component") && n.attribute("name") == Some(component));
        list.into_iter().flat_map(|c| c.descendants()).filter(|n| n.has_tag_name("configuration")).filter_map(|n| n.attribute("name")).map(String::from).collect()
    };
    let mut all = names("startup.xml", "ProjectStartupSharedConfiguration");
    all.extend(names("workspace.xml", "ProjectStartupLocalConfiguration"));
    all
}

/// The names in the project's own files: its startup file, else the `.idea` folder.
fn in_project(root: &Path) -> Vec<String> {
    read::<Shared>(&shared_file(root)).map_or_else(|| idea(root), |s| s.configurations)
}

/// The project's startup tasks in their order, each once.
pub fn load(root: &Path) -> Vec<Task> {
    let local = read_local(root);
    let shared = in_project(root).into_iter().filter(|n| !local.refused.contains(n)).map(|name| Task { ask: !local.approved.contains(&name), name });
    let mut out: Vec<Task> = Vec::new();
    // The user's own first: they need no question, also where a shared list names them again.
    for t in local.configurations.iter().map(|n| Task { name: n.clone(), ask: false }).chain(shared) {
        if !t.name.trim().is_empty() && !out.iter().any(|o| o.name == t.name) {
            out.push(t);
        }
    }
    out
}

/// Makes `names` the startup tasks. The user chose them: none of them asks here. Shared ones
/// refused on this computer stay in the project for the others.
pub fn save(root: &Path, names: &[String], runs: &RunFile) -> std::io::Result<()> {
    let old = read_local(root);
    let before = in_project(root);
    let (approved, own): (Vec<String>, Vec<String>) = names.iter().cloned().partition(|n| runs.get(n).is_some_and(|c| c.project_file));
    let refused: Vec<String> = before.iter().filter(|n| old.refused.contains(n) && !names.contains(n)).cloned().collect();
    let shared: Vec<String> = approved.iter().chain(&refused).cloned().collect();
    if before != shared {
        let path = shared_file(root);
        if shared.is_empty() && idea(root).is_empty() {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        } else {
            project::create_folder(root)?;
            let text = serde_json::to_string_pretty(&Shared { configurations: shared })?;
            platform::fs::write_atomic(&path, (text + "\n").as_bytes())?;
        }
    }
    write_local(root, &Local { configurations: own, approved, refused, restart: old.restart })
}

/// The answer to the question about `names`: start them from now on, or never ask again.
pub fn answer(root: &Path, names: &[String], start: bool) -> std::io::Result<()> {
    let mut l = read_local(root);
    let list = if start { &mut l.approved } else { &mut l.refused };
    list.extend(names.iter().cloned());
    write_local(root, &l)
}

/// The IDE is about to restart itself with `running` still going.
pub fn note_restart(root: &Path, running: Vec<String>, now: u64) -> std::io::Result<()> {
    let mut l = read_local(root);
    l.restart = Some(Restart { at: now, running });
    write_local(root, &l)
}

/// After a restart of the IDE's own: the tasks to go on with; the others had ended, and the
/// project was not opened anew. None: an ordinary start.
pub fn take_restart(root: &Path, now: u64) -> Option<Vec<String>> {
    let mut l = read_local(root);
    let r = l.restart.take()?;
    if let Err(e) = write_local(root, &l) {
        eprintln!("litebrisk: the startup tasks' state was not saved: {e}");
    }
    (now.saturating_sub(r.at) < RESTART.as_secs()).then_some(r.running)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunConfig;

    fn root(name: &str) -> PathBuf {
        platform::dirs::use_test_config_dir();
        let d = std::env::temp_dir().join(format!("litebrisk-startup {name} ї-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn runs(shared: &[&str], own: &[&str]) -> RunFile {
        let c = |n: &&str, project_file| RunConfig { name: n.to_string(), project_file, ..Default::default() };
        RunFile { configurations: shared.iter().map(|n| c(n, true)).chain(own.iter().map(|n| c(n, false))).collect(), ..Default::default() }
    }

    fn names(v: &[Task]) -> Vec<(&str, bool)> {
        v.iter().map(|t| (t.name.as_str(), t.ask)).collect()
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn shared_and_own_go_to_different_files() {
        let d = root("split");
        assert!(load(&d).is_empty());
        save(&d, &strings(&["worker", "сервер"]), &runs(&["сервер"], &["worker"])).unwrap();
        assert_eq!(names(&load(&d)), [("worker", false), ("сервер", false)]);
        let text = std::fs::read_to_string(shared_file(&d)).unwrap();
        assert!(text.contains("сервер") && !text.contains("worker"), "{text}");
        // Emptied, nothing of it stays in the project.
        save(&d, &[], &runs(&["сервер"], &[])).unwrap();
        assert!(load(&d).is_empty() && !shared_file(&d).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn what_came_with_the_project_asks_first() {
        let d = root("clone");
        std::fs::create_dir_all(d.join(project::FOLDER)).unwrap();
        std::fs::write(shared_file(&d), r#"{"configurations": ["server", "server", "evil", ""]}"#).unwrap();
        assert_eq!(names(&load(&d)), [("server", true), ("evil", true)]);
        answer(&d, &strings(&["server"]), true).unwrap();
        answer(&d, &strings(&["evil"]), false).unwrap();
        assert_eq!(names(&load(&d)), [("server", false)]);
        // A pull that adds one asks about that one.
        std::fs::write(shared_file(&d), r#"{"configurations": ["server", "evil", "new"]}"#).unwrap();
        assert_eq!(names(&load(&d)), [("server", false), ("new", true)]);
        // Refused here, it stays there for the others.
        save(&d, &strings(&["mine"]), &runs(&["server", "evil"], &["mine"])).unwrap();
        assert_eq!(names(&load(&d)), [("mine", false)]);
        assert_eq!(in_project(&d), ["evil"]);
        std::fs::write(shared_file(&d), "broken").unwrap();
        assert_eq!(names(&load(&d)), [("mine", false)]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn taken_from_the_idea_folder_until_changed_here() {
        let d = root("idea");
        std::fs::create_dir_all(d.join(".idea")).unwrap();
        let xml = r#"<project version="4"><component name="ProjectStartupSharedConfiguration"><configurations>
            <configuration name="api" id="Python.api" /></configurations></component></project>"#;
        std::fs::write(d.join(".idea/startup.xml"), xml).unwrap();
        assert_eq!(names(&load(&d)), [("api", true)]);
        // Taken out here, it does not come back from there.
        save(&d, &[], &runs(&[], &["api"])).unwrap();
        assert!(load(&d).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_restart_goes_on_with_what_ran() {
        let d = root("restart");
        save(&d, &strings(&["server", "migrate"]), &runs(&[], &["server", "migrate"])).unwrap();
        assert_eq!(take_restart(&d, 1000), None);
        note_restart(&d, strings(&["server"]), 1000).unwrap();
        assert_eq!(take_restart(&d, 1030), Some(strings(&["server"])));
        assert_eq!(take_restart(&d, 1031), None, "once");
        note_restart(&d, strings(&["server"]), 1000).unwrap();
        assert_eq!(take_restart(&d, 1000 + 3600), None, "too long ago");
        assert_eq!(load(&d).len(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }
}
