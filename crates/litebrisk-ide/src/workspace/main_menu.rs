//! The main menu (☰ in the title bar): File, Edit, View, Navigate,
//! Code, Refactor, Run, Git, Tools, Window, Help. File is laid out by hand; the others list the
//! actions of their keymap groups, so every action is reachable with the mouse. Labels go
//! through `i18n::tr`.

use super::menu_ui::Entry;
use super::Workspace;
use gpui::{App, Context, PathPromptOptions, Window};
use i18n::tr;
use keymap::{Action, ALL_ACTIONS};
use std::rc::Rc;

impl Workspace {
    pub(super) fn main_menu_entries(&self, cx: &App) -> Vec<Entry> {
        use Action as A;
        let a = |label: &str, act: Action| self.action_entry(label, act, true, false);
        let file = vec![
            a(tr("New Project…"), A::NewProject),
            a(tr("New…"), A::NewElement),
            a(tr("Scratch File"), A::NewScratchFile),
            Entry::Separator,
            a(tr("Open…"), A::OpenProject),
            a(tr("Get from Version Control…"), A::GetFromVcs),
            a(tr("Open File…"), A::OpenFile),
            a(tr("Recent Projects"), A::RecentProjects),
            Entry::Separator,
            a(tr("Close Tab"), A::CloseTab),
            a(tr("Reopen Closed Tab"), A::ReopenClosedTab),
            Entry::Separator,
            a(tr("Settings…"), A::Settings),
            a(tr("Keymap…"), A::Keymap),
            Entry::Submenu {
                label: tr("Manage IDE Settings").into(),
                entries: vec![a(tr("Export Settings…"), A::ExportSettings), a(tr("Import Settings…"), A::ImportSettings)],
            },
            Entry::Separator,
            a(tr("Save All"), A::SaveAll),
            a(tr("Reload All from Disk"), A::ReloadFromDisk),
            Entry::Separator,
            Entry::Item {
                label: tr("Exit").into(),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(|this, _, cx| {
                    if this.save_all_for_quit(cx) {
                        cx.quit();
                    }
                }),
            },
        ];
        // Editor groups give the editor the focus first, so the action applies to it.
        let group = |groups: &[&str], editor: bool| -> Vec<Entry> {
            let mut v = Vec::new();
            for (n, g) in groups.iter().enumerate() {
                if n > 0 {
                    v.push(Entry::Separator);
                }
                v.extend(ALL_ACTIONS.iter().filter(|x| x.info().group == *g).map(|x| self.action_entry(tr(x.info().title), *x, self.action_enabled(*x, cx), editor)));
            }
            v
        };
        let sub = |label: &str, entries: Vec<Entry>| Entry::Submenu { label: label.into(), entries };
        vec![
            sub(tr("File"), file),
            sub(tr("Edit"), {
                let mut v = group(&["Edit"], true);
                v.push(sub(tr("Lines"), group(&["Lines"], true)));
                v.push(Entry::Separator);
                v.extend(group(&["Find"], true));
                v
            }),
            sub(tr("View"), {
                // View › Active Editor (Show Whitespaces, Soft-Wrap).
                let mut v = group(&["View"], false);
                v.push(sub(tr("Active Editor"), group(&["Active Editor"], true)));
                // Appearance: the labels say whether the mode is on (Enter / Exit).
                v.push(sub(
                    tr("Appearance"),
                    vec![
                        a(&self.zen_label(super::zen_ui::Mode::DistractionFree), A::ToggleDistractionFreeMode),
                        a(&self.zen_label(super::zen_ui::Mode::Zen), A::ToggleZenMode),
                    ],
                ));
                v.push(Entry::Separator);
                v.extend(group(&["Tool Windows"], false));
                v
            }),
            sub(tr("Navigate"), group(&["Navigate"], false)),
            sub(tr("Code"), group(&["Code"], true)),
            sub(tr("Refactor"), group(&["Refactor"], true)),
            sub(tr("Run"), group(&["Run"], false)),
            sub(tr("Git"), group(&["Git"], false)),
            sub(tr("Tools"), group(&["Tools", "Python Console", "Python Packages", "Python Environment", "Database"], false)),
            sub(tr("Window"), group(&["Window"], false)),
            sub(tr("Help"), group(&["Help"], false)),
        ]
    }

    /// File > Open File…: files open in tabs of this project; a picked folder is a project.
    pub(super) fn open_file_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Open".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    for p in paths {
                        if p.is_dir() {
                            this.project_cmd(super::project_ui::ProjectCmd::Go(p, true), cx);
                        } else {
                            this.open_file(&p, window, cx);
                        }
                    }
                });
            }
        })
        .detach();
    }
}
