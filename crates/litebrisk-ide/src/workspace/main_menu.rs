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
    /// File › Recent Projects: the last projects but this one, each opening in a new window,
    /// then the Projects popup for the full list.
    fn recent_project_entries(&self) -> Vec<Entry> {
        let mut v: Vec<Entry> = super::project_ui::recent_projects()
            .into_iter()
            .filter(|p| !super::project_ui::same_path(p, &self.root))
            .take(10)
            .map(|p| Entry::Item {
                label: format!("{}  ·  {}", super::project_ui::folder_name(&p), p.display()),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
                    this.project_cmd(super::project_ui::ProjectCmd::Go(p.clone(), true), window, cx)
                }),
            })
            .collect();
        if v.is_empty() {
            v.push(Entry::Item { label: tr("No recent projects").into(), shortcut: String::new(), enabled: false, run: Rc::new(|_: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {}) });
        }
        v.push(Entry::Separator);
        v.push(self.action_entry(tr("Manage Recent Projects…"), Action::RecentProjects, true, false));
        v
    }

    pub(super) fn main_menu_entries(&self, cx: &App) -> Vec<Entry> {
        use Action as A;
        let a = |label: &str, act: Action| self.action_entry(label, act, true, false);
        let on = |label: &str, act: Action| self.action_entry(label, act, self.action_enabled(act, cx), false);
        let file = vec![
            a(tr("New Project…"), A::NewProject),
            a(tr("New…"), A::NewElement),
            a(tr("Scratch File"), A::NewScratchFile),
            Entry::Separator,
            a(tr("Open…"), A::OpenProject),
            a(tr("Get from Version Control…"), A::GetFromVcs),
            a(tr("Open File…"), A::OpenFile),
            Entry::Submenu { label: tr("Recent Projects").into(), entries: self.recent_project_entries() },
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
            Entry::Submenu {
                label: tr("Local History").into(),
                entries: vec![a(tr("Show History"), A::ShowLocalHistory), a(tr("Show Time Line"), A::ShowTimeLine), a(tr("Put Label…"), A::PutLabel)],
            },
            Entry::Separator,
            Entry::Submenu { label: tr("Export").into(), entries: vec![on(tr("To HTML…"), A::ExportToHtml), on(tr("To PDF…"), A::ExportToPdf)] },
            Entry::Submenu {
                label: tr("Export Notebook To").into(),
                entries: vec![
                    on(tr("HTML…"), A::ExportNotebookToHtml),
                    on(tr("Markdown…"), A::ExportNotebookToMarkdown),
                    on(tr("Python File…"), A::ExportNotebookToPython),
                ],
            },
            on(tr("Print…"), A::Print),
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
                let there = |x: &&A| x.info().group == *g && (**x != A::ToggleToursWindow || self.tours.shown());
                v.extend(ALL_ACTIONS.iter().filter(there).map(|x| self.action_entry(tr(x.info().title), *x, self.action_enabled(*x, cx), editor)));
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
                        a(&self.zen_label(super::zen_ui::Mode::Presentation), A::TogglePresentationMode),
                        a(tr("Show Pressed Shortcuts"), A::ToggleShownShortcuts),
                        sub(tr("Tool Window Buttons"), self.tool_button_entries()),
                    ],
                ));
                v.push(Entry::Separator);
                v.extend(group(&["Tool Windows"], false));
                v
            }),
            sub(tr("Navigate"), group(&["Navigate"], false)),
            sub(tr("Code"), {
                let mut v = group(&["Code"], true);
                v.push(sub(tr("Analyze Code"), group(&["Analyze Code"], false)));
                v
            }),
            sub(tr("Refactor"), group(&["Refactor"], true)),
            sub(tr("Run"), group(&["Run"], false)),
            sub(tr("Git"), self.git_menu(group(&["Git"], false))),
            sub(tr("Tools"), {
                let mut v = group(&["Tools"], false);
                v.extend([Entry::Separator, self.deploy_menu(false), Entry::Separator]);
                v.extend(group(&["Python Console", "Python Packages", "Python Environment", "Database"], false));
                v.push(Entry::Separator);
                v.push(sub(tr("Tasks & Contexts"), group(&["Tasks & Contexts"], false)));
                v.push(sub(tr("Code Tours"), group(&["Code Tours"], false)));
                v
            }),
            sub(tr("Window"), {
                let mut v = vec![sub(tr("Layouts"), self.layout_entries()), Entry::Separator];
                v.extend(group(&["Window"], false));
                v
            }),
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
                            this.project_cmd(super::project_ui::ProjectCmd::Go(p, true), window, cx);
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
