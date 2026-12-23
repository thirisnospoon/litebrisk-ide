//! Tasks: the issues that work was started on in this project, each with its branch and the
//! files that were open. Opening a task checks its branch out and brings its files back; the
//! work without a task is kept the same way. Kept in the project's state folder.

use super::super::{PopupItem, PopupKind, Tab, Target, Workspace};
use super::HubTab;
use crate::editor::secrets::masked_message;
use gpui::{Context, Window};
use hub::issues::{body_of_code, title_of_comment, Issue, IssueQuery};
use i18n::{tr, trf};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const FILE: &str = "tasks.json";
/// Tasks kept, the last used first, and files of each.
const MAX_TASKS: usize = 50;
const MAX_FILES: usize = 30;

/// Where the work was: the branch and the open files with the caret's line.
#[derive(Clone, Debug, Default, PartialEq)]
struct Place {
    branch: String,
    files: Vec<(PathBuf, usize)>,
    active: usize,
}

#[derive(Clone, Debug, PartialEq)]
struct Task {
    number: u64,
    title: String,
    place: Place,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Tasks {
    /// The number of the task that is open.
    active: Option<u64>,
    /// The work without a task.
    free: Place,
    list: Vec<Task>,
}

/// A row of Open Task….
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TaskPick {
    /// Back to a task, or to the work without one.
    Open(Option<u64>),
    /// An issue no work was started on.
    Issue(u64),
    AllIssues,
}

impl Place {
    fn json(&self) -> Value {
        let files: Vec<Value> = self.files.iter().map(|(p, l)| json!({ "path": p.to_string_lossy(), "line": l })).collect();
        json!({ "branch": self.branch, "files": files, "active": self.active })
    }

    fn of(v: &Value) -> Place {
        let file = |f: &Value| Some((PathBuf::from(f["path"].as_str()?), f["line"].as_u64()? as usize));
        Place {
            branch: v["branch"].as_str().unwrap_or_default().into(),
            files: v["files"].as_array().into_iter().flatten().filter_map(file).take(MAX_FILES).collect(),
            active: v["active"].as_u64().unwrap_or(0) as usize,
        }
    }
}

impl Tasks {
    fn load(root: &Path) -> Tasks {
        std::fs::read_to_string(project::state_file(root, FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).map(|v| Tasks::of(&v)).unwrap_or_default()
    }

    fn save(&self, root: &Path) -> std::io::Result<()> {
        project::create_state_dir(root)?;
        std::fs::write(project::state_file(root, FILE), self.json().to_string())
    }

    fn json(&self) -> Value {
        let list: Vec<Value> = self.list.iter().map(|t| json!({ "number": t.number, "title": t.title, "place": t.place.json() })).collect();
        json!({ "active": self.active, "free": self.free.json(), "tasks": list })
    }

    fn of(v: &Value) -> Tasks {
        let task = |t: &Value| Some(Task { number: t["number"].as_u64()?, title: t["title"].as_str()?.into(), place: Place::of(&t["place"]) });
        let list: Vec<Task> = v["tasks"].as_array().into_iter().flatten().filter_map(task).collect();
        Tasks { active: v["active"].as_u64().filter(|n| list.iter().any(|t| t.number == *n)), free: Place::of(&v["free"]), list }
    }

    fn task(&self, number: u64) -> Option<&Task> {
        self.list.iter().find(|t| t.number == number)
    }

    fn place(&self, of: Option<u64>) -> Option<&Place> {
        match of {
            Some(n) => self.task(n).map(|t| &t.place),
            None => Some(&self.free),
        }
    }

    /// Puts `now` away as the place of the work that is open.
    fn put_away(&mut self, now: Place) {
        match self.active.and_then(|n| self.list.iter_mut().find(|t| t.number == n)) {
            Some(t) => t.place = now,
            None => self.free = now,
        }
    }

    fn open(&mut self, number: Option<u64>) {
        self.active = number;
        if let Some(i) = number.and_then(|n| self.list.iter().position(|t| t.number == n)) {
            let t = self.list.remove(i);
            self.list.insert(0, t);
        }
    }

    fn start(&mut self, issue: &Issue, place: Place) {
        self.list.retain(|t| t.number != issue.number);
        self.list.insert(0, Task { number: issue.number, title: issue.title.clone(), place });
        self.list.truncate(MAX_TASKS);
        self.active = Some(issue.number);
    }

    /// What a commit says about the open task.
    fn message_of_open(&self) -> Option<String> {
        let t = self.task(self.active?)?;
        Some(format!("{} (#{})", t.title, t.number))
    }
}

/// The remark of a TODO in `line`, as a title.
fn todo_title(line: &str) -> String {
    let at = ["TODO", "FIXME", "HACK", "XXX"].iter().filter_map(|t| line.find(t)).min();
    at.map(|at| title_of_comment(&line[at..])).unwrap_or_default()
}

impl Workspace {
    fn tasks(&mut self) -> &mut Tasks {
        let root = &self.root;
        self.hub.tasks.get_or_insert_with(|| Tasks::load(root))
    }

    fn save_tasks(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        if let Err(e) = self.tasks().save(&root) {
            self.show_toast(trf("Cannot keep the task: {error}", &[("error", &e.to_string())]), true, cx);
        }
    }

    fn place_now(&self, cx: &Context<Self>) -> Place {
        let mut place = Place { branch: self.git(cx).and_then(|g| g.status.branch.clone()).unwrap_or_default(), ..Place::default() };
        for (i, t) in self.tabs.iter().enumerate() {
            let file = match t {
                Tab::Editor(e) => e.read(cx).path.clone().map(|p| (p, e.read(cx).caret_line_col().0)),
                Tab::Notebook(n) => Some((n.read(cx).path.clone(), 0)),
                _ => None,
            };
            let Some(f) = file.filter(|_| place.files.len() < MAX_FILES) else { continue };
            if self.active == Some(i) {
                place.active = place.files.len();
            }
            place.files.push(f);
        }
        place
    }

    /// The files of the work put away are closed, those of `place` opened. One that cannot be
    /// closed (its text could not be written) stays.
    fn bring_back(&mut self, place: &Place, window: &mut Window, cx: &mut Context<Self>) {
        for i in (0..self.tabs.len()).rev() {
            let file = match &self.tabs[i] {
                Tab::Editor(e) => e.read(cx).path.is_some(),
                Tab::Notebook(_) => true,
                _ => false,
            };
            if file {
                self.close_tab(i, window, cx);
            }
        }
        let there: Vec<&(PathBuf, usize)> = place.files.iter().filter(|(p, _)| p.is_file()).collect();
        let shown = place.files.get(place.active);
        for (path, line) in there.iter().copied().filter(|f| Some(*f) != shown).chain(shown.filter(|(p, _)| p.is_file())) {
            self.open_file(path, window, cx);
            if let Some(e) = self.active_editor().cloned() {
                e.update(cx, |e, cx| e.move_to_line(*line, cx));
            }
        }
    }

    /// Creates the issue's branch (or checks it out when it is there) and makes the issue the
    /// open task. The open files stay: the work goes on from them.
    pub(super) fn start_work(&mut self, issue: Issue, branch: String, cx: &mut Context<Self>) {
        // Checking out runs the repository's hooks.
        if !self.require_trust(cx) {
            return;
        }
        self.save_all(cx);
        let before = self.place_now(cx);
        let name = branch.clone();
        self.git_op_with(
            tr("Start Work"),
            move |r| {
                let there = r.branches().map(|b| b.into_iter().find(|b| !b.remote && b.name == name));
                let res = there.and_then(|b| match b {
                    Some(b) if b.current => Ok(()),
                    Some(b) => r.checkout(&b),
                    None => r.create_branch(&name),
                });
                (res.map(|()| trf("Working on {branch}", &[("branch", &name)])), ())
            },
            move |this, ok, (), cx| {
                if !ok {
                    return;
                }
                this.switch_task(|t| {
                    let place = Place { branch, ..before.clone() };
                    t.put_away(before);
                    t.start(&issue, place);
                }, cx);
            },
            cx,
        );
    }

    /// Opens a task that was started before, or the work without one (`None`).
    fn open_task(&mut self, number: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks().active == number {
            return self.focus_editor(window, cx);
        }
        let Some(place) = self.tasks().place(number).cloned() else { return };
        if !self.require_trust(cx) {
            return;
        }
        self.save_all(cx);
        let before = self.place_now(cx);
        let handle = window.window_handle();
        let branch = place.branch.clone();
        self.git_op_with(
            tr("Open Task"),
            move |r| {
                let res = r.branches().and_then(|all| match all.into_iter().find(|b| !b.remote && b.name == branch) {
                    Some(b) if b.current => Ok(()),
                    Some(b) => r.checkout(&b),
                    // The work was on no branch, or in a repository without a commit.
                    None if branch.is_empty() => Ok(()),
                    None => Err(git::GitError(trf("the branch {branch} is gone", &[("branch", &branch)]))),
                });
                (res.map(|()| if branch.is_empty() { tr("Task opened").to_string() } else { trf("Working on {branch}", &[("branch", &branch)]) }), ())
            },
            move |this, ok, (), cx| {
                if !ok {
                    return;
                }
                this.switch_task(|t| {
                    t.put_away(before);
                    t.open(number);
                }, cx);
                // Opening files needs the window, which a Git operation does not have.
                cx.spawn(async move |this, cx| {
                    let _ = handle.update(cx, |_, window, cx| this.update(cx, |this, cx| this.bring_back(&place, window, cx)));
                })
                .detach();
            },
            cx,
        );
    }

    /// Another task is open: its issue takes the place of the last one in the commit message.
    fn switch_task(&mut self, change: impl FnOnce(&mut Tasks), cx: &mut Context<Self>) {
        let t = self.tasks();
        let last = t.message_of_open();
        change(t);
        let next = t.message_of_open();
        self.save_tasks(cx);
        let Some(message) = self.git(cx).map(|g| g.message.clone()) else { return };
        let text = message.read(cx).text_string();
        if text.trim().is_empty() || Some(text.trim()) == last.as_deref() {
            message.update(cx, |e, cx| e.replace_all_text(&next.unwrap_or_default(), cx));
        }
    }

    /// An empty commit message on the open task's branch names its issue.
    pub(in crate::workspace) fn task_message(&mut self, cx: &mut Context<Self>) {
        if !settings::issues() {
            return;
        }
        let Some((Some(branch), message)) = self.git(cx).map(|g| (g.status.branch.clone(), g.message.clone())) else { return };
        let tasks = self.tasks();
        let here = tasks.active.and_then(|n| tasks.task(n)).is_some_and(|t| t.place.branch == branch);
        let Some(text) = tasks.message_of_open().filter(|_| here) else { return };
        if message.read(cx).text_string().trim().is_empty() {
            message.update(cx, |e, cx| e.replace_all_text(&text, cx));
        }
    }

    /// Whether issues can be read here; says why not.
    fn issues_here(&mut self, cx: &mut Context<Self>) -> bool {
        let why = if !settings::issues() {
            tr("Issues are switched off in Settings")
        } else if !self.pulls.on_github() {
            tr("Issues come from GitHub, and the project has no remote there")
        } else {
            return true;
        };
        self.show_toast(why.into(), true, cx);
        false
    }

    /// Tools › Tasks & Contexts › Open Task…: the tasks of the project, then its open issues.
    pub(in crate::workspace) fn open_tasks(&mut self, cx: &mut Context<Self>) {
        if !self.issues_here(cx) {
            return;
        }
        let t = self.tasks();
        let row = |label: String, detail: String, hint: &str, pick: TaskPick| PopupItem { label, detail, hint: hint.into(), target: Target::WorkTask(pick) };
        let mut items: Vec<PopupItem> = Vec::new();
        for t2 in &t.list {
            let hint = if t.active == Some(t2.number) { tr("open") } else { "" };
            items.push(row(format!("#{}  {}", t2.number, t2.title), t2.place.branch.clone(), hint, TaskPick::Open(Some(t2.number))));
        }
        if t.active.is_some() {
            items.push(row(tr("Work without a task").into(), t.free.branch.clone(), "", TaskPick::Open(None)));
        }
        let known: Vec<u64> = t.list.iter().map(|t| t.number).collect();
        items.push(row(tr("Show All Issues").into(), String::new(), "", TaskPick::AllIssues));
        self.structure = items;
        self.open_popup(PopupKind::Tasks);
        cx.notify();
        let Some(service) = self.hub_service() else { return };
        let task = cx.background_executor().spawn(async move { service.issues(&IssueQuery::default()) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                if !this.popup.as_ref().is_some_and(|p| p.kind == PopupKind::Tasks) {
                    return;
                }
                match res {
                    Ok(all) => {
                        let at = this.structure.len() - 1;
                        let new = all.into_iter().filter(|i| !known.contains(&i.number));
                        let new: Vec<PopupItem> = new.map(|i| row(format!("#{}  {}", i.number, i.title), i.author, "", TaskPick::Issue(i.number))).collect();
                        this.structure.splice(at..at, new);
                    }
                    Err(e) => this.show_toast(e.text, true, cx),
                }
                this.refresh_popup();
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::workspace) fn pick_task(&mut self, pick: TaskPick, window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            TaskPick::Open(n) => self.open_task(n, window, cx),
            TaskPick::AllIssues => self.show_hub(HubTab::Issues, window, cx),
            TaskPick::Issue(n) => {
                self.show_hub(HubTab::Issues, window, cx);
                let m = self.issues_model(window, cx);
                m.update(cx, |m, cx| m.show(n, cx));
            }
        }
    }

    /// Code › Create Issue…: a new issue about the selected lines or the caret's one, with a
    /// link to them. A TODO there gives the title. Nothing is sent before the form is.
    pub(in crate::workspace) fn issue_from_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.issues_here(cx) {
            return;
        }
        let place = self.active_editor().cloned().and_then(|ed| {
            let path = ed.read(cx).path.clone()?;
            let repo = self.git(cx)?.repo.clone();
            let rel = repo.rel(&path)?;
            Some((ed, repo, rel))
        });
        let Some((ed, repo, rel)) = place else {
            self.show_hub(HubTab::Issues, window, cx);
            return self.issues_model(window, cx).update(cx, |m, cx| m.open_new(String::new(), String::new(), window, cx));
        };
        let caret = ed.read(cx).caret_line_col().0 + 1;
        let lines = Self::selected_lines(&ed, cx).unwrap_or((caret, caret));
        let e = ed.read(cx);
        let code: String = (lines.0..=lines.1.min(lines.0 + 200)).map(|l| masked_message(e.buffer.line(l - 1).trim_end_matches(['\r', '\n'])) + "\n").collect();
        let title = code.lines().map(todo_title).find(|t| !t.is_empty()).unwrap_or_default();
        let text = e.buffer.rope().clone();
        // The values of an .env file stay in it.
        let secret = rel.rsplit('/').next().is_some_and(|n| n.starts_with(".env"));
        let at = if lines.0 == lines.1 { format!("{rel}:{}", lines.0) } else { format!("{rel}:{}-{}", lines.0, lines.1) };
        let lang = rel.rsplit_once('.').map_or("", |r| r.1).to_string();
        let (title, code) = if secret { Default::default() } else { (title, code) };
        let task = cx.background_executor().spawn(async move { repo.permalink(&rel, None, &text.to_string(), lines, &[]) });
        cx.spawn_in(window, async move |this, cx| {
            // A link to a commit that is not on GitHub opens nothing: the place in words, then.
            let link = task.await.ok().filter(|l| l.pushed);
            // GitHub draws the lines of a link itself, unless they are others than here.
            let code = if link.as_ref().is_some_and(|l| !l.differs) { "" } else { &code };
            let body = body_of_code(link.as_ref().map(|l| l.url.as_str()), &at, code, &lang);
            let _ = this.update_in(cx, |this, window, cx| {
                this.show_hub(HubTab::Issues, window, cx);
                this.issues_model(window, cx).update(cx, |m, cx| m.open_new(title, body, window, cx));
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(number: u64) -> Issue {
        Issue { number, title: format!("Issue {number}"), ..Issue::default() }
    }

    fn place(branch: &str, file: &str) -> Place {
        Place { branch: branch.into(), files: vec![(PathBuf::from(file), 3)], active: 0 }
    }

    #[test]
    fn each_work_keeps_its_place() {
        let mut t = Tasks::default();
        t.put_away(place("main", "a.py"));
        t.start(&issue(1), place("1-x", "a.py"));
        t.put_away(place("1-x", "б c.py"));
        t.start(&issue(2), place("2-y", "a.py"));
        assert_eq!(t.message_of_open().as_deref(), Some("Issue 2 (#2)"));
        assert_eq!(t.place(None).unwrap().branch, "main");
        assert_eq!(t.place(Some(1)).unwrap(), &place("1-x", "б c.py"));
        assert_eq!(Tasks::of(&t.json()), t);
        t.open(Some(1));
        assert_eq!((t.active, t.list[0].number), (Some(1), 1));
        t.open(None);
        assert_eq!(t.message_of_open(), None);
    }

    #[test]
    fn a_broken_file_is_no_tasks() {
        assert_eq!(Tasks::of(&json!({ "active": 9, "tasks": [{ "number": "x" }, 3] })), Tasks::default());
        assert_eq!(Tasks::of(&json!([])), Tasks::default());
    }

    #[test]
    fn titles_of_todos() {
        assert_eq!(todo_title("x = 1  # TODO(ann): cache it"), "Cache it");
        assert_eq!(todo_title("x = 1"), "");
        assert_eq!(todo_title("# FIXME перевірити 日本"), "Перевірити 日本");
    }
}
