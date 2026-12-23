//! Names of environment variables in code (`os.getenv("…")`, `os.environ["…"]`,
//! `config("…")`, `process.env.…`): completion from the project's `.env` files and run
//! configurations, Go to Declaration into the `.env` file, and a warning for a name that no
//! file defines. Only names and file names are shown, never a value. The way back, from the
//! `.env` file to the code, is in env_usages_ui.rs.

use super::env_usages_ui::{forget_mentions, is_compose, uses_in};
use super::lsp_ui::NavPos;
use super::refactor_ui::pos_of;
use super::Workspace;
use crate::editor::{DiagSource, Editor};
use gpui::{Context, Entity, Task, Window};
use i18n::{tr, trf};
use lint::{Diagnostic, Severity};
use lsp::CompletionItem;
use run::envfile::{self, Defined};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use syntax::env_names::{env_prefix, is_system_variable, may_read_env, EnvUse};
use syntax::Lang;

/// The variables of a project.
#[derive(Default)]
pub(super) struct EnvNames {
    /// The `.env` files: names can be missing from them when there are any.
    pub(super) files: Vec<PathBuf>,
    vars: Vec<Defined>,
    /// Variable and run configuration.
    configured: Vec<(String, String)>,
}

impl EnvNames {
    fn knows(&self, u: &EnvUse) -> bool {
        self.vars.iter().any(|v| u.is(&v.name)) || self.configured.iter().any(|(n, _)| u.is(n))
    }

    pub(super) fn defines(&self, name: &str) -> bool {
        self.vars.iter().any(|v| v.name == name)
    }

    /// The first run configuration that sets the variable.
    pub(super) fn configuration_of(&self, name: &str) -> Option<&str> {
        self.configured.iter().find(|(n, _)| n == name).map(|(_, c)| c.as_str())
    }
}

/// The last look at each project's files, reused for a few seconds (typing asks often).
static CACHE: Mutex<Vec<(PathBuf, Instant, Arc<EnvNames>)>> = Mutex::new(Vec::new());
const FRESH: Duration = Duration::from_secs(5);

fn cached(root: &Path) -> Option<Arc<EnvNames>> {
    CACHE.lock().ok()?.iter().find(|(r, at, _)| r == root && at.elapsed() < FRESH).map(|(.., n)| n.clone())
}

/// How a `.env` file writes the variable of a settings field, whose case does not count, as
/// far as the files were read already.
pub(super) fn defined_as(root: &Path, name: &str) -> Option<String> {
    let names = CACHE.lock().ok()?.iter().find(|(r, ..)| r == root).map(|(.., n)| n.clone())?;
    names.vars.iter().find(|v| v.name.eq_ignore_ascii_case(name)).map(|v| v.name.clone())
}

pub(super) fn lang_of(e: &Editor) -> Option<Lang> {
    Lang::from_path(e.path.as_deref()?)
}

fn is_script(lang: Lang) -> bool {
    matches!(lang, Lang::JavaScript | Lang::TypeScript | Lang::Tsx)
}

impl Workspace {
    pub(super) fn env_names(&self, cx: &mut Context<Self>) -> Task<Arc<EnvNames>> {
        let root = self.root.clone();
        if let Some(n) = cached(&root) {
            return Task::ready(n);
        }
        let configs = &self.runs.file.configurations;
        let extra: Vec<PathBuf> = configs.iter().flat_map(|c| envfile::paths(&root, c)).collect();
        let configured = configs.iter().flat_map(|c| c.env.keys().map(|k| (k.clone(), c.name.clone()))).collect();
        cx.background_executor().spawn(async move {
            let (files, vars) = envfile::project_vars(&root, extra);
            let names = Arc::new(EnvNames { files, vars, configured });
            if let Ok(mut c) = CACHE.lock() {
                c.retain(|(r, ..)| *r != root);
                c.push((root, Instant::now(), names.clone()));
            }
            names
        })
    }

    /// Part of the as-you-type check: names that no `.env` file and no run configuration has.
    pub(super) fn env_check(&mut self, ed: Entity<Editor>, version: u64, text: &str, cx: &mut Context<Self>) {
        let Some(path) = ed.read(cx).path.clone() else { return };
        if envfile::is_env_file(&path) {
            return self.env_unused_check(ed, path, version, text, cx);
        }
        let Some(lang) = lang_of(ed.read(cx)) else { return };
        if !settings::env_names() || !(may_read_env(lang, text) || is_compose(&path)) {
            ed.update(cx, |e, cx| {
                if e.diagnostics.iter().any(|d| d.code == UNDEFINED) && e.set_diagnostics(DiagSource::Env, version, Vec::new()) {
                    cx.notify();
                }
            });
            return;
        }
        let names = self.env_names(cx);
        let text = text.to_string();
        let task = cx.background_executor().spawn(async move {
            let names = names.await;
            let uses = if names.files.is_empty() { Vec::new() } else { uses_in(&path, &text) };
            // Set in the file, or read with a default elsewhere in it: it may be missing.
            let handled: HashSet<&str> = uses.iter().filter(|u| !u.needed).map(|u| u.name.as_str()).collect();
            let missing = |u: &EnvUse| {
                let n = u.name.as_str();
                !handled.contains(n) && !names.knows(u) && !is_system_variable(n) && std::env::var_os(n).is_none()
            };
            uses.iter()
                .filter(|u| missing(u))
                .map(|u| Diagnostic {
                    file: path.clone(),
                    code: UNDEFINED.into(),
                    message: trf("'{name}' is not in the project's .env files", &[("name", &u.name)]),
                    severity: Severity::Warning,
                    start: pos_of(&text, u.range.start),
                    end: pos_of(&text, u.range.end),
                    fix: None,
                    noqa_line: None,
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |_, cx| {
            let diags = task.await;
            let _ = ed.update(cx, |e, cx| {
                if e.set_diagnostics(DiagSource::Env, version, diags) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The project's code or its list of files changed: look at the open `.env` files again.
    pub(super) fn env_recheck_open(&mut self, cx: &mut Context<Self>) {
        forget_mentions();
        let open: Vec<_> = self.editors().filter(|e| e.read(cx).path.as_deref().is_some_and(envfile::is_env_file)).cloned().collect();
        for ed in open {
            ed.update(cx, |e, _| e.lint_sent = u64::MAX);
            self.schedule_lint(ed, Duration::ZERO, cx);
        }
    }

    /// A `.env` file was saved: what was known of the names is old.
    pub(super) fn env_files_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        if !saved.iter().any(|p| envfile::is_env_file(p)) {
            return self.env_recheck_open(cx);
        }
        forget_mentions();
        if let Ok(mut c) = CACHE.lock() {
            c.clear();
        }
        self.relint_all(cx);
    }

    /// Completion of a variable's name; false when the caret is in none, or the project
    /// defines no names (the language server may know some).
    pub(super) fn env_completion(&mut self, ed: &Entity<Editor>, explicit: bool, cx: &mut Context<Self>) -> bool {
        if !settings::env_names() {
            return false;
        }
        let (start, script) = {
            let e = ed.read(cx);
            let Some(lang) = lang_of(e) else { return false };
            let (line, col) = e.caret_line_col();
            let before: String = e.buffer.line(line).chars().take(col).collect();
            let Some(from) = env_prefix(lang, &before, || e.text_string().contains("decouple")) else { return false };
            (e.buffer.primary().head - before[from..].chars().count(), is_script(lang))
        };
        if cached(&self.root).is_some_and(|n| n.vars.is_empty() && n.configured.is_empty()) {
            return false;
        }
        let names = self.env_names(cx);
        let (ed, root) = (ed.clone(), self.root.clone());
        cx.spawn(async move |this, cx| {
            let names = names.await;
            let mut by_name: BTreeMap<&str, Vec<String>> = BTreeMap::new();
            let places = names.vars.iter().map(|v| (v.name.as_str(), v.path.strip_prefix(&root).unwrap_or(&v.path).to_string_lossy().replace('\\', "/")));
            for (name, place) in places.chain(names.configured.iter().map(|(n, c)| (n.as_str(), c.clone()))) {
                let list = by_name.entry(name).or_default();
                if !list.contains(&place) {
                    list.push(place);
                }
            }
            let items: Vec<CompletionItem> = by_name
                .into_iter()
                .map(|(name, places)| CompletionItem {
                    label: name.into(),
                    insert: name.into(),
                    detail: places.join(", "),
                    kind: 6,
                    sort: String::new(),
                    range: None,
                    resolve: None,
                    extra: Vec::new(),
                    doc: String::new(),
                })
                .collect();
            let _ = this.update(cx, |this, cx| {
                if items.is_empty() {
                    if explicit || script {
                        this.complete(ed, explicit, cx);
                    }
                    return;
                }
                ed.update(cx, |e, cx| {
                    // The caret may have moved on while the files were read.
                    let head = e.buffer.primary().head;
                    let typed = (start <= head).then(|| e.buffer.slice(start..head));
                    if typed.is_some_and(|t| t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
                        e.show_path_completion(items, start, cx);
                    }
                });
            });
        })
        .detach();
        true
    }

    /// A character typed: names as soon as the quote or the first letter is there.
    pub(super) fn env_typed(&mut self, ed: &Entity<Editor>, c: char, cx: &mut Context<Self>) -> bool {
        (c.is_ascii_alphanumeric() || matches!(c, '_' | '"' | '\'' | '.')) && !ed.read(cx).completion_open() && self.env_completion(ed, false, cx)
    }

    /// Ctrl+B / Ctrl+Click on a variable's name: its line in the `.env` file, or the list of
    /// them; false when the caret is on none.
    pub(super) fn env_goto(&mut self, ed: &Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let found = {
            let e = ed.read(cx);
            let (Some(path), Some(lang)) = (e.path.as_deref(), lang_of(e)) else { return false };
            let text = e.text_string();
            if !may_read_env(lang, &text) && !is_compose(path) {
                return false;
            }
            let byte = e.buffer.rope().char_to_byte(at.unwrap_or_else(|| e.buffer.primary().head).min(e.buffer.len_chars()));
            uses_in(path, &text).into_iter().find(|u| u.range.start <= byte && byte <= u.range.end).map(|u| (u, is_script(lang)))
        };
        let Some((u, script)) = found else { return false };
        // Of a settings field the language server knows more.
        let server = script || u.field.is_some();
        self.env_goto_defined(ed, u.name.clone(), server.then_some((u, at)), window, cx);
        true
    }

    /// Go to the lines that define `name`. `code`: what the code reads and where the caret is,
    /// for the language server when no file defines it.
    pub(super) fn env_goto_defined(&mut self, ed: &Entity<Editor>, name: String, code: Option<(EnvUse, Option<usize>)>, window: &mut Window, cx: &mut Context<Self>) {
        let names = self.env_names(cx);
        let ed = ed.clone();
        cx.spawn_in(window, async move |this, cx| {
            let names = names.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let hits: Vec<&Defined> = names.vars.iter().filter(|v| code.as_ref().map_or(v.name == name, |(u, _)| u.is(&v.name))).collect();
                match hits.as_slice() {
                    [one] => this.navigate_to(NavPos { path: one.path.clone(), line: one.line, col: one.cols.start }, window, cx),
                    [] if code.is_some() => this.goto_declaration(ed, code.and_then(|(_, at)| at), false, window, cx),
                    [] => {
                        this.status = match names.configuration_of(&name) {
                            Some(config) => trf("'{name}' is set in the run configuration '{config}'", &[("name", &name), ("config", config)]),
                            None if !names.files.is_empty() => trf("'{name}' is not in the project's .env files", &[("name", &name)]),
                            None => tr("The project has no .env files").into(),
                        };
                    }
                    many => {
                        let places = many.iter().map(|v| (v.path.clone(), v.line, v.cols.clone())).collect();
                        this.show_usages(trf("Declarations of '{name}'", &[("name", &name)]), places, window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The code of the warning. Upper case: ty's codes are lower case.
const UNDEFINED: &str = "ENV";
