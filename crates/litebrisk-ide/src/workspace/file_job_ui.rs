//! One job at a time that copies or deletes files: between two compared folders, or with the
//! project's server. Its window shows what will happen to which file and asks, then the
//! progress with Cancel, then what failed. The work itself can go on without the window.

use super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use compare::Progress;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, FocusHandle, KeyDownEvent, UniformListScrollHandle, Window};
use i18n::{tr, trf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ROW_H: f32 = 22.;
const MAX_ROWS_SHOWN: usize = 11;

/// A file in the window, and what happens to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FileLine {
    pub path: String,
    pub note: String,
    /// Something can be lost with this one.
    pub warn: bool,
}

/// What the window asks before anything is written.
pub(super) struct Question {
    pub title: String,
    /// What happens in a sentence, and what to look out for.
    pub text: String,
    pub warning: Option<String>,
    pub files: Vec<FileLine>,
    pub button: &'static str,
    /// Files are deleted: the button says so in red, and Enter does not press it.
    pub danger: bool,
}

type Go = Box<dyn FnOnce(&mut Workspace, &mut Context<Workspace>)>;

enum Phase {
    /// `total` is 0 while it is not known.
    Working { title: String, total: usize, progress: Arc<Progress>, started: Instant },
    Ask(Question, Go),
    Failed { title: String, files: Vec<FileLine> },
}

#[derive(Default)]
pub struct FileJob {
    phase: Option<Phase>,
    hidden: bool,
    focus: Option<FocusHandle>,
    scroll: UniformListScrollHandle,
}

impl FileJob {
    fn progress(&self) -> Option<&Arc<Progress>> {
        match &self.phase {
            Some(Phase::Working { progress, .. }) => Some(progress),
            _ => None,
        }
    }

    /// The running job for the status bar.
    pub(super) fn task(&self) -> Option<String> {
        match &self.phase {
            Some(Phase::Working { title, total, progress, .. }) => Some(progress_text(title, progress.done(), *total)),
            _ => None,
        }
    }
}

fn progress_text(title: &str, done: usize, total: usize) -> String {
    match total {
        0 => format!("{title}…"),
        _ => format!("{title}: {}/{total}", done.min(total)),
    }
}

impl Workspace {
    /// Starts a job, or shows the one that runs (None). `shown`: with the window.
    pub(super) fn file_job_start(&mut self, title: String, total: usize, shown: bool, cx: &mut Context<Self>) -> Option<Arc<Progress>> {
        if self.file_job_taken() {
            self.file_job_show(cx);
            return None;
        }
        let progress = Arc::new(Progress::default());
        self.file_job.phase = Some(Phase::Working { title, total, progress: progress.clone(), started: Instant::now() });
        self.file_job.hidden = !shown;
        // The count is redrawn a few times a second while the job runs.
        let p = progress.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let more = this.update(cx, |this, cx| {
                cx.notify();
                this.file_job.progress().is_some_and(|q| Arc::ptr_eq(&p, q))
            });
            if !more.unwrap_or(false) {
                break;
            }
        })
        .detach();
        cx.notify();
        Some(progress)
    }

    /// The next stage of the job that runs, with the same Cancel; else a new job.
    pub(super) fn file_job_continue(&mut self, next: String, count: usize, cx: &mut Context<Self>) -> Option<Arc<Progress>> {
        let Some(Phase::Working { title, total, progress, .. }) = &mut self.file_job.phase else {
            return self.file_job_start(next, count, true, cx);
        };
        progress.restart();
        (*title, *total) = (next, count);
        Some(progress.clone())
    }

    pub(super) fn file_job_show(&mut self, cx: &mut Context<Self>) {
        self.file_job.hidden = false;
        cx.notify();
    }

    pub(super) fn file_job_running(&self) -> bool {
        self.file_job.progress().is_some()
    }

    pub(super) fn file_job_cancelled(&self) -> bool {
        self.file_job.progress().is_some_and(|p| p.is_cancelled())
    }

    /// A job runs, or its window is open.
    pub(super) fn file_job_taken(&self) -> bool {
        self.file_job.phase.is_some()
    }

    /// The job ended with nothing to say.
    pub(super) fn file_job_clear(&mut self) {
        self.file_job.phase = None;
    }

    /// The job is prepared: ask before `go`, which starts the next one.
    pub(super) fn file_job_ask(&mut self, q: Question, go: impl FnOnce(&mut Workspace, &mut Context<Workspace>) + 'static, cx: &mut Context<Self>) {
        self.file_job.phase = Some(Phase::Ask(q, Box::new(go)));
        self.file_job.hidden = false;
        self.file_job.scroll = UniformListScrollHandle::new();
        cx.notify();
    }

    /// The job ended with `done` to say, and with files that failed (path, reason).
    pub(super) fn file_job_end(&mut self, done: String, failed: Vec<(String, String)>, cx: &mut Context<Self>) {
        if let Some(Phase::Working { started, progress, .. }) = self.file_job.phase.take() {
            if !progress.is_cancelled() {
                self.long_task_ended(started.elapsed());
            }
        }
        if failed.is_empty() {
            self.show_toast(done, false, cx);
        } else {
            let title = format!("{done}. {}", trf("Failed: {n}", &[("n", &failed.len().to_string())]));
            let files = failed.into_iter().map(|(path, note)| FileLine { path, note, warn: true }).collect();
            self.file_job.phase = Some(Phase::Failed { title, files });
            self.file_job.hidden = false;
        }
        self.deploy_saved_next(cx);
        cx.notify();
    }

    /// The job could not be done at all, or was cancelled.
    pub(super) fn file_job_fail(&mut self, e: String, cx: &mut Context<Self>) {
        let cancelled = self.file_job_cancelled();
        self.file_job.phase = None;
        self.show_toast(if cancelled { tr("Cancelled").into() } else { e }, !cancelled, cx);
        self.deploy_saved_next(cx);
    }

    fn file_job_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.file_job.phase {
            Some(Phase::Working { progress, .. }) => progress.cancel(),
            _ => {
                self.file_job.phase = None;
                self.focus_editor(window, cx);
                self.deploy_saved_next(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn file_job_go(&mut self, cx: &mut Context<Self>) {
        match self.file_job.phase.take() {
            Some(Phase::Ask(_, go)) => go(self, cx),
            other => self.file_job.phase = other,
        }
    }

    pub(super) fn file_job_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.file_job.hidden || self.file_job.phase.is_none() {
            return false;
        }
        match (e.keystroke.key.as_str(), &self.file_job.phase) {
            ("escape", _) | ("enter", Some(Phase::Failed { .. })) => self.file_job_close(window, cx),
            ("enter", Some(Phase::Ask(q, _))) if !q.danger => self.file_job_go(cx),
            _ => {}
        }
        true
    }

    fn file_job_lines(&self, range: std::ops::Range<usize>) -> Vec<gpui::AnyElement> {
        let files = match &self.file_job.phase {
            Some(Phase::Ask(q, _)) => &q.files,
            Some(Phase::Failed { files, .. }) => files,
            _ => return Vec::new(),
        };
        range
            .filter_map(|i| files.get(i))
            .map(|f| {
                div()
                    .h(ui_px(ROW_H))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(ui_px(12.))
                    .child(div().min_w(px(120.)).one_line().child(f.path.clone()))
                    .child(div().flex_1().min_w(px(90.)).one_line().text_color(if f.warn { Theme::warning() } else { Theme::text_dim() }).child(f.note.clone()))
                    .into_any_element()
            })
            .collect()
    }

    pub(super) fn render_file_job(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.file_job.hidden || self.file_job.phase.is_none() {
            return None;
        }
        // The window takes the focus, so that no key goes to the text behind it.
        let focus = self.file_job.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        if !focus.is_focused(window) {
            window.focus(&focus);
        }
        let note = |t: String, color| div().pb(px(8.)).text_size(ui_px(12.)).text_color(color).child(t);
        let (title, head, count) = match self.file_job.phase.as_ref()? {
            Phase::Working { title, total, progress, .. } => {
                let done = progress.done();
                let text = if progress.is_cancelled() { tr("Cancelling…").to_string() } else { progress_text(title, done, *total) };
                let part = if *total == 0 { 0. } else { done.min(*total) as f32 / *total as f32 };
                let bar = div().h(px(4.)).w_full().rounded(px(2.)).bg(Theme::divider()).child(
                    div().h_full().rounded(px(2.)).bg(Theme::accent()).w(gpui::relative(part)),
                );
                (title.clone(), div().child(note(text, Theme::text_muted())).child(bar), 0)
            }
            Phase::Ask(q, _) => {
                let head = div().child(note(q.text.clone(), Theme::text())).children(q.warning.clone().map(|w| note(w, Theme::warning())));
                (q.title.clone(), head, q.files.len())
            }
            Phase::Failed { title, files } => (title.clone(), div(), files.len()),
        };
        let list = (count > 0).then(|| {
            let h = ROW_H * count.min(MAX_ROWS_SHOWN) as f32;
            let rows = uniform_list("file-job-rows", count, cx.processor(|this, range, _, _| this.file_job_lines(range)));
            div()
                .h(ui_px(h + 2.))
                .min_h(ui_px(ROW_H * 2.))
                .border_1()
                .border_color(Theme::divider())
                .rounded(px(5.))
                .child(rows.track_scroll(self.file_job.scroll.clone()).size_full())
        });
        let close = |label| button("file-job-close", label, false).on_click(cx.listener(|this, _, window, cx| this.file_job_close(window, cx)));
        let buttons = match self.file_job.phase.as_ref()? {
            Phase::Working { .. } => vec![
                button("file-job-hide", tr("Continue in Background"), false).on_click(cx.listener(|this, _, window, cx| {
                    this.file_job.hidden = true;
                    this.focus_editor(window, cx);
                    cx.notify();
                })),
                close(tr("Cancel")),
            ],
            Phase::Ask(q, _) => {
                let go = button("file-job-go", q.button, !q.danger).when(q.danger, |b| b.bg(Theme::error()).text_color(Theme::on_error()));
                vec![close(tr("Cancel")), go.on_click(cx.listener(|this, _, _, cx| this.file_job_go(cx)))]
            }
            Phase::Failed { .. } => vec![close(tr("Close"))],
        };
        let body = dialog_frame("file-job", 680., &title)
            .track_focus(&focus)
            .child(head)
            .children(list)
            .child(div().pt(px(12.)).flex().justify_end().gap(px(8.)).children(buttons));
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }
}

#[cfg(feature = "smoke")]
impl Workspace {
    /// What the window shows: "ask <title>" / "working" / "failed <title>", and its files.
    pub(super) fn file_job_state(&self) -> Option<(String, Vec<FileLine>)> {
        Some(match self.file_job.phase.as_ref()? {
            Phase::Working { .. } => ("working".into(), Vec::new()),
            Phase::Ask(q, _) => (format!("ask {}", q.title), q.files.clone()),
            Phase::Failed { title, files } => (format!("failed {title}"), files.clone()),
        })
    }
}
