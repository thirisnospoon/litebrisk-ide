//! Names of environment variables in code (`os.getenv("…")`, `os.environ["…"]`,
//! `config("…")`, `process.env.…`): completion from the project's `.env` files and run
//! configurations, Go to Declaration into the `.env` file, and a warning for a name that no
//! file defines. Only names and file names are shown, never a value.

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
use syntax::env_names::{env_prefix, env_uses, is_system_variable, may_read_env};
use syntax::Lang;

/// The variables of a project.
#[derive(Default)]
pub(super) struct EnvNames {
    /// There is a `.env` file: names can be missing from it.
    has_files: bool,
    vars: Vec<Defined>,
    /// Variable and run configuration.
    configured: Vec<(String, String)>,
}

impl EnvNames {
    fn knows(&self, name: &str) -> bool {
        self.vars.iter().any(|v| v.name == name) || self.configured.iter().any(|(n, _)| n == name)
    }
}

/// The last look at each project's files, reused for a few seconds (typing asks often).
static CACHE: Mutex<Vec<(PathBuf, Instant, Arc<EnvNames>)>> = Mutex::new(Vec::new());
const FRESH: Duration = Duration::from_secs(5);

fn cached(root: &Path) -> Option<Arc<EnvNames>> {
    CACHE.lock().ok()?.iter().find(|(r, at, _)| r == root && at.elapsed() < FRESH).map(|(.., n)| n.clone())
}

fn lang_of(e: &Editor) -> Option<Lang> {
    Lang::from_path(e.path.as_deref()?)
}

fn is_script(lang: Lang) -> bool {
    matches!(lang, Lang::JavaScript | Lang::TypeScript | Lang::Tsx)
}

impl Workspace {
    fn env_names(&self, cx: &mut Context<Self>) -> Task<Arc<EnvNames>> {
        let root = self.root.clone();
        if let Some(n) = cached(&root) {
            return Task::ready(n);
        }
        let configs = &self.runs.file.configurations;
        let extra: Vec<PathBuf> = configs.iter().flat_map(|c| envfile::paths(&root, c)).collect();
        let configured = configs.iter().flat_map(|c| c.env.keys().map(|k| (k.clone(), c.name.clone()))).collect();
        cx.background_executor().spawn(async move {
            let (files, vars) = envfile::project_vars(&root, extra);
            let names = Arc::new(EnvNames { has_files: !files.is_empty(), vars, configured });
            if let Ok(mut c) = CACHE.lock() {
                c.retain(|(r, ..)| *r != root);
                c.push((root, Instant::now(), names.clone()));
            }
            names
        })
    }

    /// Part of the as-you-type check: names that no `.env` file and no run configuration has.
    pub(super) fn env_check(&mut self, ed: Entity<Editor>, version: u64, text: &str, cx: &mut Context<Self>) {
        let (path, lang) = {
            let e = ed.read(cx);
            let (Some(path), Some(lang)) = (e.path.clone(), lang_of(e)) else { return };
            (path, lang)
        };
        if !settings::env_names() || !may_read_env(lang, text) {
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
            let uses = syntax::parse_full(lang, &text, None).filter(|_| names.has_files).map(|t| env_uses(lang, &t, &text)).unwrap_or_default();
            // Set in the file, or read with a default elsewhere in it: it may be missing.
            let handled: HashSet<&str> = uses.iter().filter(|u| !u.needed).map(|u| u.name.as_str()).collect();
            let missing = |n: &str| !handled.contains(n) && !names.knows(n) && !is_system_variable(n) && std::env::var_os(n).is_none();
            uses.iter()
                .filter(|u| missing(&u.name))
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

    /// A `.env` file was saved: what was known of the names is old.
    pub(super) fn env_files_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        if !saved.iter().any(|p| envfile::is_env_file(p)) {
            return;
        }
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
            let Some(lang) = lang_of(e) else { return false };
            let text = e.text_string();
            if !may_read_env(lang, &text) {
                return false;
            }
            let byte = e.buffer.rope().char_to_byte(at.unwrap_or_else(|| e.buffer.primary().head).min(e.buffer.len_chars()));
            let uses = e.tree_copy().map(|t| env_uses(lang, &t, &text)).unwrap_or_default();
            uses.into_iter().find(|u| u.range.start <= byte && byte <= u.range.end).map(|u| (u.name, is_script(lang)))
        };
        let Some((name, script)) = found else { return false };
        self.env_name_goto(name, script, ed.clone(), at, window, cx);
        true
    }

    /// Goes to where the variable `name` is given a value; `script` when a language server may
    /// know the place too.
    pub(super) fn env_name_goto(&mut self, name: String, script: bool, ed: Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let names = self.env_names(cx);
        cx.spawn_in(window, async move |this, cx| {
            let names = names.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let hits: Vec<&Defined> = names.vars.iter().filter(|v| v.name == name).collect();
                match hits.as_slice() {
                    [one] => this.navigate_to(NavPos { path: one.path.clone(), line: one.line, col: one.cols.start }, window, cx),
                    // The language server may know where its type is.
                    [] if script => this.goto_declaration(ed, at, false, window, cx),
                    [] => {
                        this.status = match names.configured.iter().find(|(n, _)| *n == name) {
                            Some((_, config)) => trf("'{name}' is set in the run configuration '{config}'", &[("name", &name), ("config", config)]),
                            None if names.has_files => trf("'{name}' is not in the project's .env files", &[("name", &name)]),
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
