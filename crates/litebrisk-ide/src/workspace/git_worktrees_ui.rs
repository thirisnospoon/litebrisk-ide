//! Git › Worktrees…: the working trees of the repository, each a folder with a branch of its
//! own. Create one for a new or an existing branch, open it in a window, remove it (what would be
//! lost is said first), forget the ones whose folders are gone.

use super::folder_picker_ui::Purpose;
use super::git_flow_ui::{field, small_button, FlowDialog};
use super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use git::{local_name, worktree_folder, Branch, Worktree, WorktreeBranch, WorktreeWork};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, Focusable, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};

pub(super) struct WorktreesDialog {
    /// `None` while they are read.
    pub list: Option<Vec<Worktree>>,
    /// The worktree to remove, and what would be lost with it.
    pub confirm: Option<(Worktree, WorktreeWork)>,
    pub create: Option<Create>,
}

/// The New Worktree form.
pub(super) struct Create {
    pub branch: Entity<Editor>,
    pub dir: Entity<Editor>,
    /// Where a new branch starts.
    from: String,
    /// What the form last put into `dir`: once it differs, the user typed a folder.
    dir_auto: String,
    parent: Option<PathBuf>,
}

/// What a typed branch name means.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Plan {
    Empty,
    Add(WorktreeBranch),
    /// It is checked out in this folder.
    Taken(PathBuf),
}

fn plan(typed: &str, branches: &[Branch], worktrees: &[Worktree], from: &str) -> Plan {
    let name = typed.trim();
    if name.is_empty() {
        return Plan::Empty;
    }
    let remote = branches.iter().find(|b| b.remote && (b.name == name || local_name(b) == name));
    let local = remote.filter(|r| r.name == name).map_or(name, local_name);
    if let Some(w) = worktrees.iter().find(|w| w.branch.as_deref() == Some(local)) {
        return Plan::Taken(w.path.clone());
    }
    if branches.iter().any(|b| !b.remote && b.name == local) {
        return Plan::Add(WorktreeBranch::Existing(local.into()));
    }
    let from = remote.map_or(from, |r| r.name.as_str());
    Plan::Add(WorktreeBranch::New { name: local.into(), from: from.into() })
}

/// The changes, new files and commits of `w` as one sentence.
pub(super) fn lost(w: &WorktreeWork) -> String {
    let part = |n: usize, one: &'static str, many: &str| match n {
        0 => None,
        1 => Some(tr(one).to_string()),
        n => Some(trf(many, &[("n", &n.to_string())])),
    };
    [
        part(w.changed, i18n::mark("1 changed file"), i18n::mark("{n} changed files")),
        part(w.untracked, i18n::mark("1 new file"), i18n::mark("{n} new files")),
        part(w.commits, i18n::mark("1 commit that no branch has"), i18n::mark("{n} commits that no branch has")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

impl WorktreesDialog {
    pub fn fields(&self) -> Vec<Entity<Editor>> {
        self.create.iter().flat_map(|c| [c.branch.clone(), c.dir.clone()]).collect()
    }
}

impl Workspace {
    fn worktrees_dialog(&mut self) -> Option<&mut WorktreesDialog> {
        match &mut self.flow.dialog {
            Some(FlowDialog::Worktrees(d)) => Some(d),
            _ => None,
        }
    }

    /// The dialog; with `branch` its form is open for a worktree of it, or of a new branch from it.
    pub(super) fn open_worktrees(&mut self, branch: Option<&Branch>, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.flow.dialog = Some(FlowDialog::Worktrees(WorktreesDialog { list: None, confirm: None, create: None }));
        if let Some(b) = branch {
            self.worktree_form(b.current.then(|| b.name.clone()), window, cx);
            // The current branch is taken: only a new one from it makes sense.
            if !b.current {
                let name = local_name(b).to_string();
                if let Some(c) = self.worktrees_dialog().and_then(|d| d.create.as_ref()) {
                    c.branch.clone().update(cx, |e, cx| e.replace_all_text(&name, cx));
                }
            }
        }
        self.read_worktrees(cx);
        cx.notify();
    }

    fn read_worktrees(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let task = cx.background_executor().spawn(async move { repo.worktrees() });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let list = match res {
                    Ok(v) => v,
                    Err(e) => {
                        this.show_toast(trf("Cannot list the worktrees: {error}", &[("error", &e.to_string())]), true, cx);
                        Vec::new()
                    }
                };
                if let Some(d) = this.worktrees_dialog() {
                    d.list = Some(list);
                }
                this.worktree_branch_typed(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn worktree_form(&mut self, from: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let from = from.or_else(|| self.git(cx).and_then(|g| g.status.branch.clone())).unwrap_or_else(|| "HEAD".into());
        let (branch, dir) = (field("", cx), field("", cx));
        cx.observe(&branch, |this, _, cx| this.worktree_branch_typed(cx)).detach();
        window.focus(&branch.read(cx).focus_handle(cx));
        if let Some(d) = self.worktrees_dialog() {
            d.create = Some(Create { branch, dir, from, dir_auto: String::new(), parent: None });
        }
        cx.notify();
    }

    /// The folder follows the branch until the user types one.
    fn worktree_branch_typed(&mut self, cx: &mut Context<Self>) {
        let Some(FlowDialog::Worktrees(d)) = &self.flow.dialog else { return };
        let (Some(c), Some(main)) = (&d.create, d.list.as_ref().and_then(|l| l.first())) else { return };
        let name = c.branch.read(cx).text_string();
        if c.dir.read(cx).text_string() != c.dir_auto {
            return;
        }
        let new = match name.trim() {
            "" => String::new(),
            name => {
                let beside = c.parent.as_ref().map(|p| p.join(main.path.file_name().unwrap_or_default()));
                worktree_folder(beside.as_deref().unwrap_or(&main.path), name).to_string_lossy().into_owned()
            }
        };
        if new == c.dir_auto {
            return;
        }
        let dir = c.dir.clone();
        if let Some(c) = self.worktrees_dialog().and_then(|d| d.create.as_mut()) {
            c.dir_auto = new.clone();
        }
        dir.update(cx, |e, cx| e.replace_all_text(&new, cx));
        cx.notify();
    }

    fn worktree_browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.worktrees_dialog().and_then(|d| Some(d.list.as_ref()?.first()?.path.parent()?.to_path_buf()));
        self.choose_folder(Purpose::WorktreeDir, start, window, cx);
    }

    /// The folder picker's choice: the worktree goes into a folder of its own inside it.
    pub(super) fn worktree_dir_chosen(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.worktrees_dialog().and_then(|d| d.create.as_mut()) else { return };
        c.parent = Some(dir);
        let (field, branch) = (c.dir.clone(), c.branch.clone());
        c.dir_auto = field.read(cx).text_string();
        window.focus(&branch.read(cx).focus_handle(cx));
        self.worktree_branch_typed(cx);
    }

    fn worktree_plan(&self, d: &WorktreesDialog, cx: &gpui::App) -> Plan {
        let (Some(c), Some(g)) = (&d.create, self.git(cx)) else { return Plan::Empty };
        plan(&c.branch.read(cx).text_string(), &g.branches, d.list.as_deref().unwrap_or_default(), &c.from)
    }

    pub(super) fn worktree_create(&mut self, cx: &mut Context<Self>) {
        let Some(FlowDialog::Worktrees(d)) = &self.flow.dialog else { return };
        let Some(c) = &d.create else { return };
        let dir = PathBuf::from(c.dir.read(cx).text_string().trim().trim_matches('"'));
        let branch = match self.worktree_plan(d, cx) {
            Plan::Add(b) => b,
            Plan::Empty => return self.show_toast(tr("Enter the name of a branch").into(), true, cx),
            Plan::Taken(p) => return self.open_worktree(p, cx),
        };
        if !dir.is_absolute() {
            return self.show_toast(tr("Enter the full path of the folder").into(), true, cx);
        }
        let path = dir.clone();
        self.git_op_with(
            tr("New Worktree"),
            move |r| (r.worktree_add(&dir, &branch).map(|_| trf("Created the worktree {path}", &[("path", &dir.display().to_string())])), ()),
            move |this, ok, _, cx| {
                if ok {
                    this.open_worktree(path, cx);
                }
            },
            cx,
        );
    }

    /// Opens the worktree in `path`, at the project's folder if that is not the repository's.
    pub(super) fn open_worktree(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.flow.dialog = None;
        let inside = self.git(cx).and_then(|g| self.root.strip_prefix(g.repo.root()).ok().map(Path::to_path_buf));
        let same = inside.map(|p| path.join(p)).filter(|p| p.is_dir());
        self.ask_open_where(same.unwrap_or(path), cx);
    }

    pub(super) fn worktree_ask_remove(&mut self, w: Worktree, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let task = cx.background_executor().spawn(async move { (repo.worktree_work(&w), w) });
        cx.spawn(async move |this, cx| {
            let (work, w) = task.await;
            let _ = this.update(cx, |this, cx| {
                match work {
                    Ok(work) => {
                        if let Some(d) = this.worktrees_dialog() {
                            d.confirm = Some((w, work));
                        }
                    }
                    Err(e) => this.show_toast(trf("Cannot check the worktree for uncommitted work: {error}", &[("error", &e.to_string())]), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn worktree_remove_confirmed(&mut self, cx: &mut Context<Self>) {
        let Some((w, asked)) = self.worktrees_dialog().and_then(|d| d.confirm.take()) else { return };
        let job = move |r: &git::Repo| {
            let res = match r.worktree_work(&w) {
                Err(e) => Err(e),
                // Work done there since the question was asked.
                Ok(now) if now != asked => Err(git::GitError(tr("The worktree has changed meanwhile: look at it again").into())),
                Ok(now) => r.worktree_remove(&w.path, !now.is_empty()),
            };
            (res.map(|_| trf("Removed the worktree {path}", &[("path", &w.path.display().to_string())])), ())
        };
        self.git_op_with(tr("Remove Worktree"), job, |this, _, _, cx| this.read_worktrees(cx), cx);
    }

    fn worktree_prune(&mut self, cx: &mut Context<Self>) {
        let job = |r: &git::Repo| (r.worktree_prune().map(|_| tr("Forgot the worktrees whose folders are gone").to_string()), ());
        self.git_op_with(tr("Prune"), job, |this, _, _, cx| this.read_worktrees(cx), cx);
    }

    pub(super) fn worktrees_key(&mut self, key: &str, typing: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.worktrees_dialog() else { return false };
        match key {
            "escape" if d.confirm.is_some() => d.confirm = None,
            "escape" if d.create.is_some() => d.create = None,
            "escape" => self.close_flow(window, cx),
            // Removing takes a click.
            "enter" if typing => self.worktree_create(cx),
            _ => return false,
        }
        true
    }

    pub(super) fn render_worktrees(&self, d: &WorktreesDialog, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let frame = dialog_frame("worktrees-dialog", 720., tr("Worktrees"));
        let foot = || div().pt(px(12.)).flex().flex_shrink_0().items_center().gap(px(8.));
        if let Some((w, work)) = &d.confirm {
            let mut text = trf("Remove the folder {path}?", &[("path", &w.path.display().to_string())]);
            if let Some(b) = &w.branch {
                text.push(' ');
                text.push_str(&trf("The branch {branch} stays.", &[("branch", b)]));
            }
            return frame
                .child(div().child(text))
                .when(!work.is_empty(), |x| {
                    x.child(div().pt(px(8.)).text_color(Theme::error()).child(trf("This will be lost: {what}", &[("what", &lost(work))])))
                })
                .child(
                    foot()
                        .justify_end()
                        .child(
                            button("wt-remove-ok", if work.is_empty() { tr("Remove") } else { tr("Remove Anyway") }, true)
                                .on_click(cx.listener(|this, _, _, cx| this.worktree_remove_confirmed(cx))),
                        )
                        .child(button("wt-remove-no", tr("Cancel"), false).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(d) = this.worktrees_dialog() {
                                d.confirm = None;
                            }
                            cx.notify();
                        }))),
                )
                .into_any_element();
        }
        let gone = d.list.iter().flatten().any(|w| w.gone && w.locked.is_none());
        let rows = d.list.iter().flatten().enumerate().map(|(i, w)| {
            let head = w.head.get(..8).unwrap_or(&w.head);
            let branch = match &w.branch {
                Some(b) => b.clone(),
                None if w.bare => tr("bare repository").into(),
                None => trf("{commit} (detached)", &[("commit", head)]),
            };
            let note = if w.gone {
                tr("its folder is gone").to_string()
            } else if w.current {
                tr("this window").into()
            } else if let Some(why) = &w.locked {
                if why.is_empty() { tr("locked").into() } else { trf("locked: {reason}", &[("reason", why)]) }
            } else if w.main {
                tr("main").into()
            } else {
                String::new()
            };
            let (open, remove) = (!w.current && !w.gone && !w.bare, !w.current && !w.main && !w.gone && w.locked.is_none());
            let (path, tree) = (w.path.clone(), w.clone());
            div()
                .id(("wt-row", i))
                .w_full()
                .px(px(8.))
                .py(px(4.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .hover(|s| s.bg(Theme::hover_row()))
                .child(crate::icons::ui_icon(if w.current { "star" } else { "git-branch" }, 14., if w.current { Theme::hues().orange } else { Theme::text_muted() }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().one_line().child(match w.path.file_name() {
                            // The end of a long path is cut off, and it is what tells the folders apart.
                            Some(name) => format!("{branch} · {}", name.to_string_lossy()),
                            None => branch,
                        }))
                        .child(div().one_line().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(w.path.display().to_string())),
                )
                .child(div().flex_shrink_0().max_w(px(180.)).one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(note))
                .when(open, |x| x.child(small_button(("wt-open", i), tr("Open"), false).on_click(cx.listener(move |this, _, _, cx| this.open_worktree(path.clone(), cx)))))
                .when(remove, |x| {
                    x.child(small_button(("wt-remove", i), tr("Remove…"), false).on_click(cx.listener(move |this, _, _, cx| this.worktree_ask_remove(tree.clone(), cx))))
                })
        });
        let form = d.create.as_ref().map(|c| {
            let label = |t: &'static str| div().w(px(80.)).flex_shrink_0().text_color(Theme::text_muted()).child(t);
            let field_el = |e: &Entity<Editor>, placeholder: &'static str| {
                let focused = e.read(cx).focus_handle(cx).is_focused(window);
                ui_kit::editor_field(e, placeholder, focused, false, ui_kit::CONTROL_H, cx).flex_1().min_w_0()
            };
            let means = match self.worktree_plan(d, cx) {
                Plan::Empty => tr("A new branch, or one that exists already").to_string(),
                Plan::Taken(p) => trf("This branch is checked out in {path}", &[("path", &p.display().to_string())]),
                Plan::Add(WorktreeBranch::Existing(_)) => tr("Checks out the existing branch").into(),
                Plan::Add(WorktreeBranch::New { from, .. }) => trf("A new branch from {branch}", &[("branch", &from)]),
            };
            div()
                .pt(px(10.))
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(8.))
                .child(div().flex().items_center().gap(px(8.)).child(label(tr("Branch:"))).child(field_el(&c.branch, tr("feature/name"))))
                .child(div().pl(px(88.)).text_size(ui_px(12.)).text_color(Theme::text_dim()).child(means))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(label(tr("Folder:")))
                        .child(field_el(&c.dir, tr("Folder of the new worktree")))
                        .child(button("wt-browse", tr("Browse…"), false).on_click(cx.listener(|this, _, w, cx| this.worktree_browse(w, cx)))),
                )
        });
        let creating = form.is_some();
        frame
            .child(
                div()
                    .pb(px(8.))
                    .text_color(Theme::text_muted())
                    .child(tr("A worktree is another folder of this repository with its own branch: work on two branches at once without stashing.")),
            )
            .child(
                div()
                    .id("wt-list")
                    .flex_1()
                    .min_h(ui_px(48.))
                    .max_h(ui_px(260.))
                    .overflow_y_scroll()
                    .when(d.list.is_none(), |x| x.child(div().p(px(8.)).text_color(Theme::text_muted()).child(tr("Loading…"))))
                    .children(rows),
            )
            .children(form)
            .child(
                foot()
                    .when(gone, |x| x.child(button("wt-prune", tr("Forget Missing"), false).on_click(cx.listener(|this, _, _, cx| this.worktree_prune(cx)))))
                    .child(div().flex_1())
                    .map(|x| {
                        if creating {
                            x.child(button("wt-create", tr("Create"), true).on_click(cx.listener(|this, _, _, cx| this.worktree_create(cx))))
                        } else {
                            x.child(button("wt-new", tr("New Worktree…"), true).on_click(cx.listener(|this, _, w, cx| this.worktree_form(None, w, cx))))
                        }
                    })
                    .child(button("wt-close", tr("Close"), false).on_click(cx.listener(|this, _, w, cx| this.close_flow(w, cx)))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_name_means() {
        let b = |name: &str, remote| Branch { name: name.into(), remote, current: name == "main", hash: String::new(), upstream: None };
        let branches = [b("main", false), b("fix", false), b("origin/main", true), b("origin/feature/x", true)];
        let trees = [Worktree { path: "/p".into(), branch: Some("main".into()), current: true, main: true, ..Default::default() }];
        let of = |name: &str| plan(name, &branches, &trees, "main");
        let new = |name: &str, from: &str| Plan::Add(WorktreeBranch::New { name: name.into(), from: from.into() });
        assert_eq!(of("  "), Plan::Empty);
        assert_eq!(of("main"), Plan::Taken("/p".into()));
        assert_eq!(of("origin/main"), Plan::Taken("/p".into()));
        assert_eq!(of(" fix "), Plan::Add(WorktreeBranch::Existing("fix".into())));
        assert_eq!(of("feature/x"), new("feature/x", "origin/feature/x"));
        assert_eq!(of("origin/feature/x"), new("feature/x", "origin/feature/x"));
        assert_eq!(of("нова"), new("нова", "main"));
    }

    #[test]
    fn what_is_lost() {
        assert_eq!(lost(&WorktreeWork { changed: 1, untracked: 3, commits: 0 }), "1 changed file, 3 new files");
        assert_eq!(lost(&WorktreeWork { commits: 2, ..Default::default() }), "2 commits that no branch has");
    }
}
