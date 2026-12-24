//! Newer versions of the dependencies in requirements files and `pyproject.toml`
//! (run::env::versions): notes after them in the editor, and Alt+Enter to take them.
//!
//! Asking the package index tells it what the project uses, so it is off until asked for: in
//! Settings, or with Alt+Enter in such a file. Then the index is asked in the background when a
//! file is opened, and only for a trusted project; while the file is edited, what is known
//! already is used.

use super::problems_ui::Intent;
use super::quality_ui::update::Wanted;
use super::{PopupItem, Target, Workspace};
use crate::editor::version_notes::VersionNote;
use crate::editor::Editor;
use gpui::{Context, Entity};
use i18n::{tr, trf};
use run::env::{installed, versions};
use std::collections::HashMap;

fn note(n: versions::Note) -> VersionNote {
    let newer = n.newer.as_ref().map(|v| trf("{version} available", &[("version", &v.version)]));
    let installed = n.installed.map(|v| trf("{version} installed", &[("version", &v)]));
    let action = n.newer.as_ref().map(|v| trf("Update '{name}' to {version}", &[("name", &n.name), ("version", &v.version)])).unwrap_or_default();
    let to = n.newer.as_ref().map(|v| (n.name.clone(), v.version.clone()));
    VersionNote { newer: to, at: n.at, label: newer.into_iter().chain(installed).collect::<Vec<_>>().join(", "), action, edit: n.newer.map(|v| v.edit) }
}

impl Workspace {
    /// Part of the as-you-type check of a file with dependencies.
    pub(super) fn versions_check(&mut self, ed: Entity<Editor>, version: u64, text: &str, cx: &mut Context<Self>) {
        let Some(path) = ed.read(cx).path.clone().filter(|p| versions::has_dependencies(p)) else { return };
        let on = settings::package_versions() && !platform::trust::restricted();
        let Some(python) = self.interpreter(cx).filter(|_| on) else {
            return ed.update(cx, |e, cx| e.set_version_notes(version, Vec::new(), cx));
        };
        let open: std::collections::HashSet<_> = self.editors().map(|e| e.entity_id()).collect();
        self.versions_asked.retain(|id| open.contains(id));
        let ask = self.versions_asked.insert(ed.entity_id());
        let (root, text) = (self.root.clone(), text.to_string());
        let task = cx.background_executor().spawn(async move {
            let mut deps = versions::dependencies(&path, &text);
            // The project's own file may name another index, and says which Pythons it is for.
            let project = root.join("pyproject.toml");
            if path != project {
                if let Ok(t) = std::fs::read_to_string(&project) {
                    let p = versions::dependencies(&project, &t);
                    deps.private |= p.private;
                    deps.python = deps.python.or(p.python);
                }
            }
            let have = installed::dists(&python.path).unwrap_or_default();
            // What was installed from a folder or Git is no name for the index.
            let mut names: Vec<String> = deps.list.iter().map(|d| d.name.clone()).filter(|n| !have.get(n).is_some_and(|d| d.is_direct())).collect();
            names.sort();
            names.dedup();
            let releases = if deps.private { HashMap::new() } else { versions::releases(&python.path, &root, &names, ask) };
            let have = have.into_iter().map(|(n, d)| (n, d.version)).collect();
            versions::notes(&deps, &releases, &have, &python.version).into_iter().map(note).collect::<Vec<_>>()
        });
        cx.spawn(async move |_, cx| {
            let notes = task.await;
            let _ = ed.update(cx, |e, cx| e.set_version_notes(version, notes, cx));
        })
        .detach();
    }

    pub(super) fn show_versions(&mut self, cx: &mut Context<Self>) {
        let mut s = settings::current();
        s.package_versions = true;
        settings::apply(&s);
        if let Err(e) = settings::save(&s) {
            self.status = trf("Cannot save settings: {err}", &[("err", &e.to_string())]);
        }
        self.relint_all(cx);
    }

    /// Alt+Enter: turns the notes on when they are off; the update on the caret's line, and all of the file's at once.
    pub(super) fn version_items(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Vec<PopupItem> {
        if !settings::package_versions() {
            let deps = ed.read(cx).path.as_deref().is_some_and(versions::has_dependencies) && !platform::trust::restricted();
            let label = tr("Show newer versions of dependencies").into();
            let detail = tr("asks the package index").into();
            return deps.then(|| PopupItem { label, detail, hint: String::new(), target: Target::Intention(Box::new(Intent::ShowVersions)) }).into_iter().collect();
        }
        let (here, all) = ed.read(cx).version_updates();
        let item = |label: String, notes: Vec<VersionNote>| {
            let edits = notes.into_iter().filter_map(|n| n.edit).collect();
            PopupItem { label, detail: tr("Package versions").into(), hint: String::new(), target: Target::Intention(Box::new(Intent::Edits(edits))) }
        };
        let n = all.len();
        let mut out: Vec<PopupItem> = Vec::new();
        for n in here {
            let newer = n.newer.clone();
            out.push(item(n.action.clone(), vec![n]));
            out.extend(newer.map(|(name, version)| PopupItem {
                label: trf("What changes for this project in {name} {version}", &[("name", &name), ("version", &version)]),
                detail: tr("downloads it to read it").into(),
                hint: String::new(),
                target: Target::Intention(Box::new(Intent::WhatChanges(Wanted { name, version }))),
            }));
        }
        if n > 1 {
            out.push(item(trf("Update all {n} dependencies with newer versions", &[("n", &n.to_string())]), all));
        }
        out
    }
}
