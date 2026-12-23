//! ▶ on the shell commands of a project's Markdown files, in the editor and in the preview: a
//! card shows the exact text, and its Run sends that to the Terminal. The commands are a
//! file's, so they need a trusted project, and none runs without that click.

use super::Workspace;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, ClipboardItem, Context, Focusable, KeyDownEvent, Pixels, Point, SharedString, Size, Window};
use i18n::{mark, tr, trf};
use markdown::shell::{chain, Dialect, ShellBlock, ShellCommand};
use platform::shell::Shell;
use std::path::{Path, PathBuf};

const CARD_W: f32 = 460.;

/// The open card.
pub(super) struct DocCard {
    at: Point<Pixels>,
    /// The file's folder: a new tab starts there.
    dir: PathBuf,
    block: ShellBlock,
    /// The shell for it (an index into `platform::shell::shells`), its name and its syntax.
    shell: Option<(usize, &'static str, Dialect)>,
}

/// The shell that runs a command that `needs` one: the default one unless another is asked for.
fn shell_for(shells: &[Shell], needs: Option<Dialect>) -> Option<(usize, &'static str, Dialect)> {
    let find = |label: &str| shells.iter().position(|s| s.label == label);
    let windows = find("PowerShell").is_some();
    let (index, dialect) = match (windows, needs) {
        (true, None | Some(Dialect::PowerShell)) => (find("PowerShell")?, Dialect::PowerShell),
        (true, Some(Dialect::Cmd)) => (find("Command Prompt")?, Dialect::Cmd),
        (true, Some(Dialect::Posix)) => (find("Git Bash")?, Dialect::Posix),
        // fish has a syntax of its own.
        (false, Some(Dialect::Posix)) if shells.first()?.program.ends_with("fish") => (find("bash").or_else(|| find("zsh"))?, Dialect::Posix),
        (false, None | Some(Dialect::Posix)) => (0, Dialect::Posix),
        (false, Some(_)) => return None,
    };
    Some((index, shells.get(index)?.label, dialect))
}

/// Why nothing here runs a command for `needs`.
fn no_shell(needs: Option<Dialect>) -> &'static str {
    match needs {
        Some(Dialect::PowerShell) => mark("This is for PowerShell, which the Terminal does not have here"),
        Some(Dialect::Cmd) => mark("This is for the Windows Command Prompt"),
        _ => mark("This is for bash, which is not installed here (Git for Windows has it)"),
    }
}

/// Whether the shell `pid` waits for a command: it runs no program.
fn at_prompt(pid: u32, label: &str) -> bool {
    let all = platform::process::processes();
    let mut busy: Vec<String> = platform::process::descendants(&all, pid).into_iter().map(|p| p.name.to_lowercase()).filter(|n| n != "conhost.exe").collect();
    // Git's bash.exe starts the real one.
    if label == "Git Bash" {
        if let Some(i) = busy.iter().position(|n| n == "bash.exe") {
            busy.remove(i);
        }
    }
    busy.is_empty()
}

impl Workspace {
    /// ▶ was clicked at `at`: on one command, or on the opening fence of a block.
    pub(super) fn open_doc_commands(&mut self, file: &Path, block: ShellBlock, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !run::traceback::in_project(&self.root, &file.to_string_lossy()) {
            self.status = tr("Commands run only from Markdown files of this project").into();
            return cx.notify();
        }
        if !self.require_trust(cx) {
            return;
        }
        let shell = shell_for(&platform::shell::shells(), block.needs());
        let dir = file.parent().unwrap_or(&self.root).to_path_buf();
        self.menu = None;
        self.doc_card = Some(DocCard { at, dir, block, shell });
        // Its keys are the workspace's, not the editor's.
        window.focus(&self.focus);
        cx.notify();
    }

    fn close_doc_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc_card.take().is_some() {
            self.focus_editor(window, cx);
            cx.notify();
        }
    }

    /// Runs command `index` of the card, or all of them; with `edit` the text is only typed.
    fn run_doc_command(&mut self, index: Option<usize>, edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.doc_card.as_ref() else { return };
        let Some(shell) = card.shell else { return };
        let text = match index.map(|i| card.block.commands.get(i)) {
            Some(Some(c)) => c.text.clone(),
            None if card.block.runs_whole() => chain(&card.block.commands, shell.2),
            _ => return,
        };
        let dir = card.dir.clone();
        self.doc_card = None;
        // Trust may have been taken back while the card was open.
        if !self.require_trust(cx) {
            return;
        }
        // The tab of the last command, unless a program runs in it: `cd` and variables stay.
        let last = self.doc_tab.and_then(|id| Some((id, self.terminal.as_ref()?.read(cx).shell_pid(id, shell.1)?)));
        let idle = cx.background_executor().spawn(async move { last.filter(|(_, pid)| at_prompt(*pid, shell.1)).map(|(id, _)| id) });
        cx.spawn_in(window, async move |this, cx| {
            let tab = idle.await;
            let _ = this.update_in(cx, |this, window, cx| this.type_doc_command(&text, edit, tab, shell, dir, window, cx));
        })
        .detach();
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn type_doc_command(
        &mut self,
        text: &str,
        edit: bool,
        tab: Option<u64>,
        shell: (usize, &'static str, Dialect),
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let first = self.terminal.as_ref().is_none_or(|t| t.read(cx).is_empty());
        if first {
            self.open_terminal_in(dir.clone(), window, cx);
        }
        let Some(panel) = self.terminal.clone() else { return };
        // The tab may have been closed while the processes were looked through.
        let tab = tab.filter(|id| panel.read(cx).shell_pid(*id, shell.1).is_some());
        let id = panel.update(cx, |p, cx| {
            cx.notify();
            match tab {
                Some(id) => {
                    p.select_tab(id);
                    Some(id)
                }
                None => p.new_docs_tab(shell.0, dir, first),
            }
        });
        // Without a tab the Terminal shows why.
        if let Some(id) = id {
            self.doc_tab = Some(id);
            let p = panel.read(cx);
            if edit {
                p.type_text(text);
            } else {
                text.lines().for_each(|l| p.type_line(l));
            }
            self.status = if edit { tr("Typed the command in the Terminal: press Enter there to run it").into() } else { tr("Running the command in the Terminal").into() };
        }
        self.bottom = Some(super::BottomTool::Terminal);
        window.focus(&panel.read(cx).focus_handle(cx));
        cx.notify();
    }

    /// Keys while the card is open: Enter runs a single command, any other key closes it.
    pub(super) fn doc_commands_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(card) = self.doc_card.as_ref() else { return false };
        let single = card.block.commands.len() == 1 && !card.block.commands[0].template && card.shell.is_some();
        if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() && single {
            self.run_doc_command(Some(0), false, window, cx);
        } else {
            self.close_doc_commands(window, cx);
        }
        true
    }

    pub(super) fn render_doc_commands(&self, viewport: Size<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.doc_card.as_ref()?;
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        let w = CARD_W.min(vw - 16.);
        let x = f32::from(card.at.x).min(vw - w - 8.).max(8.);
        let below = f32::from(card.at.y) < vh / 2.;
        let rows = card.block.commands.iter().enumerate().map(|(i, c)| self.render_doc_command(i, c, card.shell.is_some(), cx)).collect::<Vec<_>>();
        let whole = card.block.runs_whole() && card.shell.is_some();
        let note = match card.shell {
            Some((_, label, _)) => trf("Runs in the Terminal: {shell}", &[("shell", label)]),
            None => tr(no_shell(card.block.needs())).to_string(),
        };
        let all = card.block.commands.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("\n");
        let footer = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .pt(px(8.))
            .child(div().flex_1().min_w_0().text_size(ui_px(11.5)).text_color(if card.shell.is_some() { Theme::text_dim() } else { Theme::warning() }).child(note))
            .child(ui_kit::button("doc-copy", tr("Copy"), true, false).on_click(cx.listener(move |this, _, w, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(all.clone()));
                this.close_doc_commands(w, cx);
            })))
            .when(whole, |d| {
                d.child(ui_kit::button("doc-run-all", tr("Run All"), true, true).on_click(cx.listener(|this, _, w, cx| this.run_doc_command(None, false, w, cx))))
            });
        Some(
            div()
                .id("doc-commands")
                .occlude()
                .absolute()
                .left(px(x))
                .map(|d| if below { d.top(px(f32::from(card.at.y) + 10.)) } else { d.bottom(px(vh - f32::from(card.at.y) + 10.)) })
                .w(px(w))
                .max_h(px(vh / 2. - 20.))
                .p(px(10.))
                .flex()
                .flex_col()
                .bg(Theme::panel())
                .border_1()
                .border_color(Theme::divider())
                .rounded(px(8.))
                .map(ui_kit::floating)
                .text_size(ui_px(13.))
                .text_color(Theme::text())
                .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_doc_commands(window, cx)))
                .child(div().id("doc-commands-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(6.)).children(rows))
                .child(footer)
                .into_any_element(),
        )
    }

    fn render_doc_command(&self, i: usize, c: &ShellCommand, runs: bool, cx: &mut Context<Self>) -> AnyElement {
        let button = |id: &'static str, icon: &'static str, color: gpui::Hsla, tip: &'static str| {
            let b = div().id((id, i)).flex_shrink_0().size(ui_px(24.)).flex().items_center().justify_center().rounded(px(ui_kit::RADIUS));
            ui_kit::button_states(b.cursor_pointer(), false)
                .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.into())).into())
                .child(crate::icons::ui_icon(icon, 14., color))
        };
        div()
            .flex()
            .items_start()
            .gap(px(4.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(ui_kit::RADIUS))
                    .bg(Theme::panel_alt())
                    .font_family(mono_font())
                    .text_size(ui_px(12.5))
                    .child(SharedString::from(c.text.clone())),
            )
            // A here-document or a loop is not typed for editing: its lines would run.
            .when(runs && !c.text.contains('\n'), |d| {
                d.child(button("doc-type", "pencil", Theme::text_muted(), tr("Type it in the Terminal without running it")).on_click(cx.listener(move |this, _, w, cx| this.run_doc_command(Some(i), true, w, cx))))
            })
            .when(runs && !c.template, |d| d.child(button("doc-run", "play", Theme::run_icon(), tr("Run in Terminal")).on_click(cx.listener(move |this, _, w, cx| this.run_doc_command(Some(i), false, w, cx)))))
            .into_any_element()
    }

    /// The card's commands and shell; and its buttons.
    #[cfg(feature = "smoke")]
    pub(super) fn doc_card_for_smoke(&self) -> Option<(Vec<String>, Option<&'static str>)> {
        self.doc_card.as_ref().map(|c| (c.block.commands.iter().map(|c| c.text.clone()).collect(), c.shell.map(|s| s.1)))
    }

    #[cfg(feature = "smoke")]
    pub(super) fn run_doc_command_for_smoke(&mut self, index: Option<usize>, edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.run_doc_command(index, edit, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shells(labels: &[(&'static str, &str)]) -> Vec<Shell> {
        labels.iter().map(|(label, program)| Shell { label, program: program.to_string(), args: Vec::new() }).collect()
    }

    #[test]
    fn the_shell_for_a_command() {
        let label = |shells: &[Shell], needs| shell_for(shells, needs).map(|s| s.1);
        let windows = shells(&[("PowerShell", "powershell.exe"), ("Command Prompt", "cmd.exe"), ("Git Bash", "bash.exe")]);
        assert_eq!(label(&windows, None), Some("PowerShell"));
        assert_eq!(label(&windows, Some(Dialect::Cmd)), Some("Command Prompt"));
        assert_eq!(label(&windows, Some(Dialect::Posix)), Some("Git Bash"));
        assert_eq!(label(&windows[..2], Some(Dialect::Posix)), None);
        let unix = shells(&[("Shell", "/usr/bin/fish"), ("bash", "/bin/bash")]);
        assert_eq!((label(&unix, None), label(&unix, Some(Dialect::Posix)), label(&unix, Some(Dialect::PowerShell))), (Some("Shell"), Some("bash"), None));
        assert_eq!(label(&unix[..1], Some(Dialect::Posix)), None);
        assert_eq!(label(&shells(&[("Shell", "/bin/zsh")]), Some(Dialect::Posix)), Some("Shell"));
    }
}
