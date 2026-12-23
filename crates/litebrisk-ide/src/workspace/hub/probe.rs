//! What `smoke/hub.rs` sees of the tabs and presses in them.

use super::actions::{Cmd, RunTab};
use super::issues::IssueCmd;
use super::HubTab;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use hub::issues::IssueWrite;
use hub::runs::Act;

/// The Actions tab as numbers and words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub runs: usize,
    pub state: String,
    pub nodes: usize,
    pub jobs: usize,
    pub log_lines: usize,
    pub log_at: String,
    pub hits: usize,
    pub notes: usize,
    pub artifacts: usize,
    pub inputs: usize,
    pub trend: usize,
    pub question: String,
    pub error: String,
}

impl Workspace {
    pub fn actions_seen(&self, cx: &gpui::App) -> Seen {
        let Some(a) = self.hub.actions.as_ref().map(|a| a.read(cx)) else { return Seen::default() };
        let s = a.shown.as_ref();
        let log = s.and_then(|s| s.logs.get(&s.job?));
        Seen {
            runs: a.runs.len(),
            state: s.map(|s| s.run.state.label().to_string()).unwrap_or_default(),
            nodes: s.map_or(0, |s| s.nodes.len()),
            jobs: s.and_then(|s| s.jobs.as_ref()).map_or(0, Vec::len),
            log_lines: log.map_or(0, |l| l.shown_rows()),
            log_at: log.and_then(|l| l.current_text()).unwrap_or_default(),
            hits: log.map_or(0, |l| l.hit_count()),
            notes: s.map_or(0, |s| s.notes()),
            artifacts: s.and_then(|s| s.artifacts.as_ref()?.as_ref().ok()).map_or(0, Vec::len),
            inputs: a.form.as_ref().map_or(0, |f| f.fields().len()),
            trend: a.trend.as_ref().and_then(|t| t.1.as_ref().ok()).map_or(0, |t| t.points.len()),
            question: a.confirm.as_ref().map(|c| c.question()).unwrap_or_default(),
            error: a.error.clone().unwrap_or_default(),
        }
    }

    /// One step of the smoke in the Actions tab.
    pub fn actions_do(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.hub.actions.clone() else { return };
        m.update(cx, |m, cx| match what {
            "jobs" => m.set_tab(RunTab::Jobs, cx),
            "log" => m.set_tab(RunTab::Log, cx),
            "notes" => m.set_tab(RunTab::Annotations, cx),
            "artifacts" => m.set_tab(RunTab::Artifacts, cx),
            "trend" => m.set_tab(RunTab::Trend, cx),
            "form" => m.run_cmd(Cmd::OpenForm(11), window, cx),
            "submit" => m.submit_form(cx),
            "send" => m.send(window, cx),
            "all branches" => m.run_cmd(Cmd::Branch(None), window, cx),
            "refresh" => m.refresh(cx),
            "times" => m.log_times = !m.log_times,
            "open matrix" => {
                if let Some(s) = m.shown.as_mut() {
                    let ids: Vec<String> = s.nodes.iter().filter(|n| n.folds()).map(|n| n.id.clone()).collect();
                    s.open.extend(ids);
                }
            }
            "rerun failed" => {
                if let Some(r) = m.shown.as_ref().map(|s| s.run.clone()) {
                    m.run_cmd(Cmd::Ask(Act::RerunFailed { run: r.id, number: r.number, debug: true }), window, cx);
                }
            }
            "error place" => m.open_code("shop/prices.py", 7, 1, cx),
            _ => panic!("no such step: {what}"),
        });
        cx.notify();
    }

    pub fn issues_do(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_hub(HubTab::Issues, window, cx);
        let m = self.issues_model(window, cx);
        m.update(cx, |m, cx| match what {
            "comment" => {
                m.open_comment(window, cx);
                if let Some(e) = &m.comment {
                    e.update(cx, |e, cx| e.replace_all_text("Fixed in the **next** release", cx));
                }
            }
            "start" => m.open_start(window, cx),
            "close" => {
                if let Some(number) = m.issue().map(|i| i.number) {
                    m.run_cmd(IssueCmd::Ask(IssueWrite::Close { number, declined: false }), window, cx);
                }
            }
            _ => panic!("no such step: {what}"),
        });
        cx.notify();
    }

    /// Issues in the list, comments of the shown one, the question, the new issue's title and text.
    pub fn issues_seen(&self, cx: &gpui::App) -> (usize, usize, String, String, String) {
        let Some(m) = self.hub.issues.as_ref().map(|m| m.read(cx)) else { return Default::default() };
        let comments = m.shown.as_ref().and_then(|s| s.detail.as_ref()).map_or(0, |d| d.comments.len());
        let form = m.form.as_ref().map(|f| (f.title.read(cx).text_string(), f.body.read(cx).text_string())).unwrap_or_default();
        (m.count(), comments, m.confirm.as_ref().map(|c| c.question()).unwrap_or_default(), form.0, form.1)
    }
}
