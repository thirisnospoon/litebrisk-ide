//! Window › Layouts: which tool windows are open and how large, under a name, to come back to
//! with one shortcut. The layouts are of this computer, for every project: `tool-layouts.json`
//! in the settings folder.

use super::menu_ui::Entry;
use super::{PopupItem, PopupKind, Target, Workspace};
use gpui::{Context, Window};
use i18n::{tr, trf};
use keymap::Action;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Sizes in pixels, those the user dragged; the window they were in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Sizes {
    pub window: (f32, f32),
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<f32>,
    /// Bottom tool windows' heights by title.
    pub bottom: BTreeMap<String, f32>,
}

impl Sizes {
    /// The same in a window of size `window`: a smaller one takes its share off, so a layout
    /// from a large screen leaves the editor its room on a laptop; a larger one changes
    /// nothing.
    pub(super) fn fit(&self, window: (f32, f32)) -> Sizes {
        let share = |now: f32, then: f32| if now > 0. && then > now { now / then } else { 1. };
        let (w, h) = (share(window.0, self.window.0), share(window.1, self.window.1));
        // Lists get unreadable long before the window gets that narrow.
        let side = |s: Option<f32>| s.map(|s| (s * w).max(s.min(240.)).round());
        let bottom = self.bottom.iter().map(|(k, s)| (k.clone(), (s * h).max(s.min(180.)).round()));
        Sizes { window, left: side(self.left), right: side(self.right), bottom: bottom.collect() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Layout {
    name: String,
    /// The open tool windows, by the names of their buttons.
    tools: Vec<String>,
    #[serde(default)]
    sizes: Sizes,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Layouts {
    /// The one Restore Current Layout brings back; none: the default one.
    #[serde(skip_serializing_if = "Option::is_none")]
    current: Option<String>,
    layouts: Vec<Layout>,
}

fn store() -> PathBuf {
    platform::dirs::config_dir().join("tool-layouts.json")
}

impl Layouts {
    fn load(path: &Path) -> std::io::Result<Layouts> {
        match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| std::io::Error::other(format!("{}: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Layouts::default()),
            Err(e) => Err(e),
        }
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        platform::fs::write_atomic(path, serde_json::to_string_pretty(self)?.as_bytes())
    }

    fn get(&self, name: &str) -> Option<&Layout> {
        self.layouts.iter().find(|l| l.name == name)
    }

    fn put(&mut self, layout: Layout) {
        self.current = Some(layout.name.clone());
        match self.layouts.iter_mut().find(|l| l.name == layout.name) {
            Some(l) => *l = layout,
            None => self.layouts.push(layout),
        }
    }

    /// A layout that had the name `to` gives way.
    fn rename(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        self.layouts.retain(|l| l.name != to);
        if let Some(l) = self.layouts.iter_mut().find(|l| l.name == from) {
            l.name = to.into();
        }
        if self.current.as_deref() == Some(from) {
            self.current = Some(to.into());
        }
    }

    fn delete(&mut self, name: &str) {
        self.layouts.retain(|l| l.name != name);
        if self.current.as_deref() == Some(name) {
            self.current = None;
        }
    }
}

impl Workspace {
    /// The Window › Layouts menu.
    pub(super) fn layout_entries(&self) -> Vec<Entry> {
        let all = Layouts::load(&store()).unwrap_or_default();
        let item = |label: String, run: super::menu_ui::MenuFn| Entry::Item { label, shortcut: String::new(), enabled: true, run };
        let mark = |on: bool, name: &str| format!("{}{name}", if on { "✓ " } else { "   " });
        let mut v = vec![
            self.action_entry(tr("Save Current Layout as New…"), Action::SaveLayoutAsNew, true, false),
            self.action_entry(tr("Restore Current Layout"), Action::RestoreCurrentLayout, true, false),
            Entry::Separator,
            item(mark(all.current.is_none(), tr("Default Layout")), Rc::new(|this, window, cx| this.restore_layout(None, window, cx))),
        ];
        for l in &all.layouts {
            let on = all.current.as_deref() == Some(&l.name);
            let with = |f: fn(&mut Workspace, &str, &mut Window, &mut Context<Workspace>)| -> super::menu_ui::MenuFn {
                let name = l.name.clone();
                Rc::new(move |this, window, cx| f(this, &name, window, cx))
            };
            v.push(Entry::Submenu {
                label: mark(on, &l.name),
                entries: vec![
                    item(tr("Restore").into(), with(|this, name, window, cx| this.restore_layout(Some(name), window, cx))),
                    item(tr("Save Current Layout Here").into(), with(|this, name, window, cx| this.save_layout(name, window, cx))),
                    item(
                        tr("Rename…").into(),
                        with(|this, name, _, cx| {
                            this.layout_renamed = Some(name.into());
                            this.open_popup(PopupKind::LayoutName);
                            cx.notify();
                        }),
                    ),
                    Entry::Separator,
                    item(tr("Delete").into(), with(|this, name, _, cx| this.edit_layouts(|l| l.delete(name), trf("Layout '{name}' deleted", &[("name", name)]), cx))),
                ],
            });
        }
        v
    }

    pub(super) fn ask_layout_name(&mut self) {
        self.layout_renamed = None;
        self.open_popup(PopupKind::LayoutName);
    }

    pub(super) fn layout_name_items(&self, q: &str) -> Vec<PopupItem> {
        let name = q.trim();
        if name.is_empty() {
            return Vec::new();
        }
        let exists = self.layout_renamed.as_deref() != Some(name) && Layouts::load(&store()).is_ok_and(|l| l.get(name).is_some());
        let label = match &self.layout_renamed {
            Some(old) => trf("Rename '{old}' to '{name}'", &[("old", old), ("name", name)]),
            None => trf("Save the layout as '{name}'", &[("name", name)]),
        };
        let detail = if exists { tr("replaces the layout of this name").into() } else { String::new() };
        vec![PopupItem { label, detail, hint: "Enter".into(), target: Target::LayoutName(name.into()) }]
    }

    pub(super) fn layout_named(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.layout_renamed.take() {
            Some(old) => self.edit_layouts(|l| l.rename(&old, name), trf("Layout '{old}' is now '{name}'", &[("old", &old), ("name", name)]), cx),
            None => self.save_layout(name, window, cx),
        }
    }

    fn edit_layouts(&mut self, edit: impl FnOnce(&mut Layouts), done: String, cx: &mut Context<Self>) {
        // Read anew: another window may have changed them. A broken file is not written over.
        let res = Layouts::load(&store()).and_then(|mut l| {
            edit(&mut l);
            l.save(&store())
        });
        match res {
            Ok(()) => self.status = done,
            Err(e) => self.show_toast(trf("The layouts were not saved: {error}", &[("error", &e.to_string())]), true, cx),
        }
        cx.notify();
    }

    pub(super) fn save_layout(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        // What Zen Mode and the like hide belongs to the layout.
        self.leave_zen(window, cx);
        let layout = Layout { name: name.into(), tools: self.open_tools(), sizes: self.split_sizes() };
        self.edit_layouts(|l| l.put(layout), trf("Layout '{name}' saved", &[("name", name)]), cx);
    }

    pub(super) fn restore_current_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = Layouts::load(&store()).ok().and_then(|l| l.current);
        self.restore_layout(current.as_deref(), window, cx);
    }

    /// Opens and closes tool windows as layout `name` has them; `None`: the default layout.
    fn restore_layout(&mut self, name: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let all = match Layouts::load(&store()) {
            Ok(l) => l,
            Err(e) => return self.show_toast(trf("Cannot read the layouts: {error}", &[("error", &e.to_string())]), true, cx),
        };
        let layout = name.and_then(|n| all.get(n)).cloned();
        self.leave_zen(window, cx);
        let (tools, sizes) = layout.as_ref().map_or_else(|| (vec!["project".to_string()], Sizes::default()), |l| (l.tools.clone(), l.sizes.clone()));
        self.set_split_sizes(&sizes);
        self.open_only(&tools, window, cx);
        let current = layout.map(|l| l.name);
        let done = trf("Layout: {name}", &[("name", current.as_deref().unwrap_or(tr("Default Layout")))]);
        if all.current == current {
            self.status = done;
        } else {
            self.edit_layouts(|l| l.current = current, done, cx);
        }
        self.focus_editor(window, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(name: &str) -> Layout {
        let sizes = Sizes { window: (1920., 1080.), left: Some(480.), right: None, bottom: [("Git".to_string(), 540.)].into() };
        Layout { name: name.into(), tools: vec!["project".into(), "git".into()], sizes }
    }

    #[test]
    fn a_smaller_window_takes_its_share() {
        let s = layout("x").sizes;
        let laptop = s.fit((1093., 614.));
        assert_eq!((laptop.left, laptop.bottom["Git"]), (Some(273.), 307.));
        assert_eq!(s.fit((2560., 1440.)).left, Some(480.));
        // Small ones stay readable; an unknown window changes nothing.
        let narrow = Sizes { left: Some(200.), ..s.clone() };
        assert_eq!(narrow.fit((1093., 614.)).left, Some(200.));
        assert_eq!(s.fit((0., 0.)).left, Some(480.));
        assert_eq!(Sizes::default().fit((1093., 614.)).left, None);
    }

    #[test]
    fn saved_renamed_deleted() {
        let mut l = Layouts::default();
        l.put(layout("Code"));
        l.put(layout("Огляд 🐍"));
        l.put(Layout { tools: vec![], ..layout("Code") });
        assert_eq!((l.layouts.len(), l.current.as_deref()), (2, Some("Code")));
        assert!(l.get("Code").unwrap().tools.is_empty());
        l.rename("Code", "Code");
        assert_eq!(l.layouts.len(), 2);
        l.rename("Code", "Огляд 🐍");
        assert_eq!((l.layouts.len(), l.current.as_deref()), (1, Some("Огляд 🐍")));
        l.delete("missing");
        l.delete("Огляд 🐍");
        assert_eq!(l, Layouts::default());
    }

    #[test]
    fn kept_in_a_file() {
        let p = std::env::temp_dir().join(format!("litebrisk-layouts-{}.json", std::process::id()));
        assert_eq!(Layouts::load(&p).unwrap(), Layouts::default());
        let mut l = Layouts::default();
        l.put(layout("Code"));
        l.save(&p).unwrap();
        assert_eq!(Layouts::load(&p).unwrap(), l);
        std::fs::write(&p, r#"{"layouts": [{"name": "Old", "tools": ["gone"]}], "later": 1}"#).unwrap();
        assert_eq!(Layouts::load(&p).unwrap().layouts[0].name, "Old");
        std::fs::write(&p, "broken").unwrap();
        assert!(Layouts::load(&p).is_err());
        let _ = std::fs::remove_file(&p);
    }
}
