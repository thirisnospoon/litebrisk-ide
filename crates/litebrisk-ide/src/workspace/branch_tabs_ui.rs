//! Tabs per branch: when the branch changes (from the IDE or outside it) the tabs open on the
//! old one are kept with their positions, and the ones the new branch had come back. A branch
//! that was not left before keeps what is open. Files with unsaved edits and tabs that are not
//! files stay in any case. Kept in the project's state folder.

use super::tabs_ui::{Pane, Split};
use super::{Tab, Workspace};
use gpui::{AppContext, Context, Window};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const FILE: &str = "branch-tabs.json";
/// Branches remembered: the ones left last.
const MAX_BRANCHES: usize = 50;
const MAX_TABS: usize = 40;

#[derive(Clone, Debug, Default, PartialEq)]
struct SavedTab {
    path: PathBuf,
    line: usize,
    col: usize,
    scroll: f32,
    pinned: bool,
    active: bool,
    /// In the second group of a split.
    second: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Layout {
    tabs: Vec<SavedTab>,
    /// The second group has the focus.
    second: bool,
    /// Split side by side (`true`) or stacked.
    vertical: Option<bool>,
}

#[derive(Default)]
pub(super) struct BranchTabs {
    /// What was open when a Git operation began: afterwards the editors have read other files.
    before: Option<Layout>,
    /// The tabs of this branch are on their way: what is open is not its own yet.
    pending: Option<String>,
}

impl Layout {
    fn to_json(&self, root: &Path) -> Value {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| {
                let path = t.path.strip_prefix(root).unwrap_or(&t.path).to_string_lossy().replace('\\', "/");
                json!({ "path": path, "line": t.line, "col": t.col, "scroll": t.scroll, "pinned": t.pinned, "active": t.active, "second": t.second })
            })
            .collect();
        json!({ "tabs": tabs, "second": self.second, "vertical": self.vertical })
    }

    fn from_json(v: &Value, root: &Path) -> Option<Layout> {
        let n = |v: &Value| v.as_u64().unwrap_or(0) as usize;
        let on = |v: &Value| v.as_bool().unwrap_or(false);
        let tab = |t: &Value| {
            Some(SavedTab {
                path: root.join(t["path"].as_str()?).components().collect(),
                line: n(&t["line"]),
                col: n(&t["col"]),
                scroll: t["scroll"].as_f64().unwrap_or(0.) as f32,
                pinned: on(&t["pinned"]),
                active: on(&t["active"]),
                second: on(&t["second"]),
            })
        };
        Some(Layout { tabs: v["tabs"].as_array()?.iter().filter_map(tab).collect(), second: on(&v["second"]), vertical: v["vertical"].as_bool() })
    }
}

/// Keeps `leaving`, and reads what the branch `to` had. Newest first in the file.
fn exchange(root: &Path, leaving: Option<(&str, &Layout)>, to: &str) -> std::io::Result<Option<Layout>> {
    let file = project::state_file(root, FILE);
    // Missing or broken: nothing is remembered yet.
    let mut all: Vec<Value> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let had = all.iter().find(|b| b["branch"] == to).and_then(|b| Layout::from_json(b, root));
    if let Some((name, layout)) = leaving {
        all.retain(|b| b["branch"] != name);
        let mut v = layout.to_json(root);
        v["branch"] = name.into();
        all.insert(0, v);
        all.truncate(MAX_BRANCHES);
        project::create_state_dir(root)?;
        platform::fs::write_atomic(&file, Value::from(all).to_string().as_bytes())?;
    }
    Ok(had)
}

/// The file a tab shows, for tabs that are files.
fn tab_file(t: &Tab, cx: &gpui::App) -> Option<PathBuf> {
    match t {
        Tab::Editor(e) => e.read(cx).path.clone(),
        Tab::Notebook(v) => Some(v.read(cx).path.clone()),
        Tab::Image(v) => Some(v.read(cx).path.clone()),
        _ => None,
    }
}

impl Workspace {
    fn tab_layout(&self, cx: &gpui::App) -> Layout {
        let mine = (&self.tabs, self.active);
        let (first, second) = match &self.split {
            None => (mine, None),
            Some(s) if s.second => ((&s.other.tabs, s.other.active), Some(mine)),
            Some(s) => (mine, Some((&s.other.tabs, s.other.active))),
        };
        let mut tabs = Vec::new();
        for (second, (pane, active)) in std::iter::once((false, first)).chain(second.map(|p| (true, p))) {
            for (i, t) in pane.iter().enumerate() {
                let Some(path) = tab_file(t, cx) else { continue };
                let (mut line, mut col, mut scroll) = (0, 0, 0.);
                if let Tab::Editor(e) = t {
                    let e = e.read(cx);
                    (line, col) = e.caret_line_col();
                    scroll = e.scroll_top();
                }
                tabs.push(SavedTab { path, line, col, scroll, pinned: self.pinned.contains(&t.entity_id()), active: active == Some(i), second });
            }
        }
        tabs.truncate(MAX_TABS);
        Layout { tabs, second: self.split.as_ref().is_some_and(|s| s.second), vertical: self.split.as_ref().map(|s| s.vertical) }
    }

    /// A Git operation begins: it may change the branch and with it the open files.
    pub(super) fn note_tabs(&mut self, cx: &gpui::App) {
        if settings::current().branch_tabs {
            self.flow.tabs.before = Some(self.tab_layout(cx));
        }
    }

    /// The branch seen by a refresh. `None`: a detached HEAD, which has no tabs of its own.
    pub(super) fn branch_seen(&mut self, old: Option<String>, new: Option<String>, cx: &mut Context<Self>) {
        // An operation still running keeps its note for the refresh after it.
        let before = if self.git(cx).is_some_and(|g| g.busy.is_none()) { self.flow.tabs.before.take() } else { None };
        let (Some(old), Some(new)) = (old, new) else { return };
        if old == new || !settings::current().branch_tabs {
            return;
        }
        let own = self.flow.tabs.pending.as_deref() != Some(old.as_str());
        let layout = own.then(|| before.unwrap_or_else(|| self.tab_layout(cx)));
        self.flow.tabs.pending = Some(new.clone());
        let (root, to, handle) = (self.root.clone(), new.clone(), self.flow.window);
        let task = cx.background_executor().spawn(async move { exchange(&root, layout.as_ref().map(|l| (old.as_str(), l)), &to) });
        cx.spawn(async move |this, cx| {
            let had = task.await;
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.flow.tabs.pending.as_deref() != Some(new.as_str()) {
                        return;
                    }
                    this.flow.tabs.pending = None;
                    match had {
                        Ok(Some(l)) => this.restore_tabs(l, window, cx),
                        Ok(None) => {}
                        Err(e) => this.status = i18n::trf("The tabs of the branch were not saved: {error}", &[("error", &e.to_string())]),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn restore_tabs(&mut self, saved: Layout, window: &mut Window, cx: &mut Context<Self>) {
        let focused = window.focused(cx);
        let in_tabs = self.active.and_then(|i| self.tabs.get(i)).is_some_and(|t| t.focus(cx).is_focused(window));
        // Neither is what the user did.
        let (recent, closed) = (self.recent.clone(), self.closed.clone());
        if let Some(s) = self.split.take() {
            self.tabs.extend(s.other.tabs);
        }
        let wanted = |p: &Path| saved.tabs.iter().any(|t| t.path == p);
        for i in (0..self.tabs.len()).rev() {
            let unsaved = matches!(&self.tabs[i], Tab::Editor(e) if e.read(cx).buffer.is_dirty());
            if !unsaved && tab_file(&self.tabs[i], cx).is_some_and(|p| !wanted(&p)) {
                self.close_tab(i, window, cx);
            }
        }
        for t in &saved.tabs {
            if !t.path.is_file() {
                continue;
            }
            self.open_file(&t.path, window, cx);
            if let Some(Tab::Editor(e)) = self.active.and_then(|i| self.tabs.get(i)).filter(|x| tab_file(x, cx).as_ref() == Some(&t.path)) {
                if !e.read(cx).buffer.is_dirty() {
                    e.update(cx, |e, cx| e.restore_view(t.line, t.col, t.scroll, cx));
                }
            }
        }
        self.arrange(&saved, cx);
        (self.recent, self.closed) = (recent, closed);
        match focused.filter(|_| !in_tabs) {
            Some(f) => window.focus(&f),
            None => self.focus_editor(window, cx),
        }
    }

    /// Puts the open tabs in the order and the groups of `saved`; others go after the first group.
    fn arrange(&mut self, saved: &Layout, cx: &gpui::App) {
        let mut rest = std::mem::take(&mut self.tabs);
        let mut panes = [Pane::default(), Pane::default()];
        for t in &saved.tabs {
            let Some(i) = rest.iter().position(|x| tab_file(x, cx).as_ref() == Some(&t.path)) else { continue };
            let tab = rest.remove(i);
            if t.pinned {
                self.pinned.insert(tab.entity_id());
            } else {
                self.pinned.remove(&tab.entity_id());
            }
            let pane = &mut panes[usize::from(t.second && saved.vertical.is_some())];
            if t.active {
                pane.active = Some(pane.tabs.len());
            }
            pane.tabs.push(tab);
        }
        let [mut first, mut second] = panes;
        first.tabs.extend(rest);
        for p in [&mut first, &mut second] {
            let id = p.active.and_then(|i| p.tabs.get(i)).map(|t| t.entity_id());
            // Pinned tabs come first; the order is theirs otherwise.
            p.tabs.sort_by_key(|t| !self.pinned.contains(&t.entity_id()));
            p.active = id.and_then(|id| p.tabs.iter().position(|t| t.entity_id() == id)).or((!p.tabs.is_empty()).then_some(0));
        }
        if first.tabs.is_empty() || second.tabs.is_empty() {
            let one = if first.tabs.is_empty() { second } else { first };
            (self.tabs, self.active) = (one.tabs, one.active);
            return;
        }
        let (mine, other) = if saved.second { (second, first) } else { (first, second) };
        (self.tabs, self.active) = (mine.tabs, mine.active);
        self.split = Some(Split { other, second: saved.second, vertical: saved.vertical.unwrap_or(true) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_branch_keeps_its_own() {
        platform::dirs::use_test_config_dir();
        let root = std::env::temp_dir().join(format!("litebrisk-branch-tabs é-{}", std::process::id()));
        let tab = |p: &str, line| SavedTab { path: root.join(p).components().collect(), line, col: 2, scroll: 14.5, active: line == 3, ..Default::default() };
        let main = Layout { tabs: vec![tab("src/ключ.py", 3), tab("a b.py", 0)], second: true, vertical: Some(false) };
        assert_eq!(exchange(&root, Some(("main", &main)), "fix/x").unwrap(), None);
        let fix = Layout::default();
        assert_eq!(exchange(&root, Some(("fix/x", &fix)), "main").unwrap(), Some(main.clone()));
        // Left with nothing open: that comes back too.
        assert_eq!(exchange(&root, None, "fix/x").unwrap(), Some(fix.clone()));
        for i in 0..MAX_BRANCHES {
            exchange(&root, Some((&format!("b{i}"), &fix)), "main").unwrap();
        }
        assert_eq!(exchange(&root, None, "main").unwrap(), None, "the oldest go");
        // A broken file is no reason to fail.
        std::fs::write(project::state_file(&root, FILE), "{oops").unwrap();
        assert_eq!(exchange(&root, Some(("main", &main)), "x").unwrap(), None);
        assert_eq!(exchange(&root, None, "main").unwrap(), Some(main));
    }
}
