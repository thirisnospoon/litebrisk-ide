//! File › Print…, Export to HTML and PDF, and Export Notebook To. The page is made by
//! `html_page.rs`. Litebrisk IDE has no printing of its own: a page to print opens in the
//! browser, which shows its print dialog, and a PDF is written by Chrome, Edge or another
//! Chromium browser without a window. Without one of them the page opens for the browser's own
//! "Save as PDF".

use super::{Tab, Workspace};
use crate::helper_python::{output, Failure};
use crate::html_page::{self, Options, Subject};
use crate::markdown_view::Mode;
use gpui::{App, Context, Window};
use i18n::{tr, trf};
use keymap::Action;
use notebook::Notebook;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

const PDF_LIMIT: Duration = Duration::from_secs(120);
/// Pages in the temp folder are for the browser to read once.
const KEEP: Duration = Duration::from_secs(24 * 3600);
const TEMP: &str = "litebrisk-page-";

/// A new folder in the temp folder, and the old ones gone.
fn temp_folder() -> std::io::Result<PathBuf> {
    static N: AtomicU32 = AtomicU32::new(0);
    let temp = std::env::temp_dir();
    for e in std::fs::read_dir(&temp)?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(TEMP)) {
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|d| d > KEEP));
        if old {
            // Still open in a browser: the next time.
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let dir = temp.join(format!("{TEMP}{}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed), notebook::new_id()));
    std::fs::create_dir(&dir)?;
    Ok(dir)
}

/// Writes a page for the browser to the temp folder.
pub(super) fn temp_page(html: &str) -> Result<PathBuf, String> {
    let file = temp_folder().map_err(|e| e.to_string())?.join("page.html");
    std::fs::write(&file, html).map_err(|e| e.to_string())?;
    Ok(file)
}

/// The page as a PDF, by a Chromium browser with a profile of its own.
fn pdf(browser: &Path, html: &str) -> Result<Vec<u8>, String> {
    let dir = temp_folder().map_err(|e| e.to_string())?;
    let (page, out) = (dir.join("page.html"), dir.join("page.pdf"));
    std::fs::write(&page, html).map_err(|e| e.to_string())?;
    let mut cmd = platform::process::command(browser);
    let quiet = ["--headless=new", "--disable-gpu", "--disable-extensions", "--disable-background-networking", "--disable-component-update", "--disable-sync"];
    cmd.args(quiet).args(["--no-first-run", "--no-default-browser-check", "--no-pdf-header-footer"]);
    cmd.arg(format!("--user-data-dir={}", dir.join("profile").display())).arg(format!("--print-to-pdf={}", out.display())).arg(&page).current_dir(&dir);
    let done = output(cmd, None, PDF_LIMIT, &AtomicBool::new(false));
    let bytes = std::fs::read(&out).ok().filter(|b| b.starts_with(b"%PDF"));
    // The browser may hold its profile for a moment more: what stays goes with the old ones.
    let _ = std::fs::remove_dir_all(&dir);
    match (bytes, done) {
        (Some(b), _) => Ok(b),
        (None, Err(Failure::TimedOut)) => Err(trf("{browser} did not finish in {n} seconds", &[("browser", dap::cdp::browser::label(browser)), ("n", &PDF_LIMIT.as_secs().to_string())])),
        (None, Err(Failure::Failed(e))) => Err(e),
        (None, _) => Err(trf("{browser} made no PDF", &[("browser", dap::cdp::browser::label(browser))])),
    }
}

/// What an export writes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Html,
    Pdf,
    Python,
    Markdown,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Format::Html => "html",
            Format::Pdf => "pdf",
            Format::Python => "py",
            Format::Markdown => "md",
        }
    }
}

enum Done {
    Saved,
    /// There is no browser that writes a PDF: the page to open in the one there is.
    Page(PathBuf),
}

/// Makes the file and writes it.
fn write(subject: Subject, format: Format, to: &Path, o: &Options) -> Result<Done, String> {
    let save = |to: &Path, bytes: &[u8]| platform::fs::write_atomic(to, bytes).map_err(|e| e.to_string());
    match (format, subject) {
        (Format::Python, Subject::Notebook { notebook, .. }) => save(to, notebook::export::to_python(&notebook).as_bytes())?,
        (Format::Markdown, Subject::Notebook { notebook, .. }) => {
            let nb = if o.hide_secrets { html_page::masked_notebook(*notebook) } else { *notebook };
            let folder = format!("{}_files", to.file_stem().unwrap_or_default().to_string_lossy());
            let (text, pictures) = notebook::export::to_markdown(&nb, &folder, html_page::unsupported());
            if !pictures.is_empty() {
                let dir = to.with_file_name(&folder);
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                for (name, bytes) in &pictures {
                    save(&dir.join(name), bytes)?;
                }
            }
            save(to, text.as_bytes())?;
        }
        (Format::Pdf, subject) => match dap::cdp::browser::find(None) {
            Some(browser) => save(to, &pdf(&browser, &html_page::build(subject, o))?)?,
            None => return Ok(Done::Page(temp_page(&html_page::build(subject, &Options { print: true, ..o.clone() }))?)),
        },
        (_, subject) => save(to, html_page::build(subject, o).as_bytes())?,
    }
    Ok(Done::Saved)
}

impl Workspace {
    fn active_notebook(&self) -> Option<&gpui::Entity<crate::notebook_view::NotebookView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Notebook(v)) => Some(v),
            _ => None,
        }
    }

    /// Whether one of these actions has what it needs in the active tab.
    pub(super) fn export_enabled(&self, a: Action, cx: &App) -> bool {
        match a {
            Action::ExportNotebookToPython => self.active_notebook().is_some_and(|v| v.read(cx).notebook(cx).language() == "python"),
            Action::ExportNotebookToHtml | Action::ExportNotebookToMarkdown => self.active_notebook().is_some(),
            _ => self.active_notebook().is_some() || self.active_editor().is_some_and(|e| e.read(cx).read_error.is_none()),
        }
    }

    /// The active tab as it is now, saved or not. A selection of several lines goes alone.
    fn export_subject(&self, cx: &mut Context<Self>) -> Option<Subject> {
        if let Some(v) = self.active_notebook() {
            let v = v.read(cx);
            let notebook: Box<Notebook> = Box::new(v.notebook(cx));
            return Some(Subject::Notebook { path: v.path.clone(), title: v.title.clone(), notebook });
        }
        let ed = self.active_editor()?.clone();
        let (title, path) = (ed.read(cx).title(), ed.read(cx).path.clone().unwrap_or_default());
        let rendered = self.markdown_view(&ed).is_some_and(|v| v.read(cx).mode == Mode::Preview);
        if rendered {
            return Some(Subject::Markdown { path, title, text: ed.read(cx).text_string() });
        }
        let (first, text) = ed.read(cx).lines_to_print();
        let path = if path.as_os_str().is_empty() { PathBuf::from(&title) } else { path };
        Some(Subject::Code { path, title, first, text, lang: ed.read(cx).code_lang() })
    }

    fn page_options(&self, paper: bool, print: bool) -> Options {
        Options { root: self.root.clone(), hide_secrets: settings::hide_secrets(), paper, print }
    }

    pub(super) fn export_action(&mut self, a: Action, window: &mut Window, cx: &mut Context<Self>) {
        if !self.export_enabled(a, cx) {
            self.status = match a {
                Action::ExportNotebookToPython if self.active_notebook().is_some() => tr("Only a Python notebook can be exported to a Python file").into(),
                Action::ExportNotebookToHtml | Action::ExportNotebookToMarkdown | Action::ExportNotebookToPython => tr("Open a notebook to export it").into(),
                _ => tr("Open a text file or a notebook to print or export it").into(),
            };
            cx.notify();
            return;
        }
        match a {
            Action::ExportToPdf => self.export_to(Format::Pdf, window, cx),
            Action::ExportNotebookToPython => self.export_to(Format::Python, window, cx),
            Action::ExportNotebookToMarkdown => self.export_to(Format::Markdown, window, cx),
            Action::Print => self.print(cx),
            _ => self.export_to(Format::Html, window, cx),
        }
    }

    fn print(&mut self, cx: &mut Context<Self>) {
        let Some(subject) = self.export_subject(cx) else { return };
        let o = self.page_options(true, true);
        let job = cx.background_executor().spawn(async move { temp_page(&html_page::build(subject, &o)) });
        cx.spawn(async move |this, cx| {
            let page = job.await;
            let _ = this.update(cx, |t, cx| {
                t.status = match page.and_then(|p| crate::links::open_report(cx, &p)) {
                    Ok(()) => tr("The page is open in your browser, with its print dialog").into(),
                    Err(e) => trf("Cannot print: {error}", &[("error", &e)]),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn export_to(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        let Some(subject) = self.export_subject(cx) else { return };
        let (dir, name) = match &subject {
            Subject::Code { path, title, .. } => (path.parent().map(Path::to_path_buf), title.clone()),
            Subject::Markdown { path, title, .. } | Subject::Notebook { path, title, .. } => {
                (path.parent().map(Path::to_path_buf), Path::new(title).file_stem().map_or(title.clone(), |s| s.to_string_lossy().into_owned()))
            }
        };
        let dir = dir.filter(|d| d.is_dir()).unwrap_or_else(|| self.root.clone());
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("{name}.{}", format.extension())));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(to))) = rx.await else { return };
            let _ = this.update(cx, |t, cx| t.export_file(subject, format, to, cx));
        })
        .detach();
    }

    fn export_file(&mut self, subject: Subject, format: Format, to: PathBuf, cx: &mut Context<Self>) {
        // Code is for paper and mail; a notebook or a document takes the reader's colors.
        let o = self.page_options(format == Format::Pdf || matches!(subject, Subject::Code { .. }), false);
        let name = subject.title().to_string();
        self.status = trf("Exporting {file}…", &[("file", &name)]);
        cx.notify();
        let file = to.clone();
        let job = cx.background_executor().spawn(async move { write(subject, format, &file, &o) });
        cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |t, cx| {
                let (text, error) = match done {
                    Ok(Done::Saved) => (trf("Exported to {file}", &[("file", &to.display().to_string())]), false),
                    Ok(Done::Page(page)) => match crate::links::open_report(cx, &page) {
                        Ok(()) => (tr("No Chrome, Edge or other Chromium browser was found to write the PDF. The page is open in your browser: choose Save as PDF in its print dialog.").into(), false),
                        Err(e) => (e, true),
                    },
                    Err(e) => (trf("Cannot export {file}: {error}", &[("file", &name), ("error", &e)]), true),
                };
                t.status = text.clone();
                t.show_toast(text, error, cx);
            });
        })
        .detach();
    }

    /// The export without the dialog that asks for the file.
    #[cfg(feature = "smoke")]
    pub(super) fn smoke_export(&mut self, a: Action, to: PathBuf, cx: &mut Context<Self>) {
        let Some(subject) = self.export_subject(cx) else { return };
        let format = match a {
            Action::ExportToPdf => Format::Pdf,
            Action::ExportNotebookToPython => Format::Python,
            Action::ExportNotebookToMarkdown => Format::Markdown,
            _ => Format::Html,
        };
        self.export_file(subject, format, to, cx);
    }
}
