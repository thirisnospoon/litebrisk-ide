//! An environment variable from its `.env` file to the code and back: Find Usages (Alt+F7)
//! and Ctrl+B on the name in either, Rename (Shift+F6) in all of them at once, and greyed
//! names in a `.env` file that nothing in the project reads.

use super::env_ui::lang_of;
use super::lsp_ui::NavPos;
use super::refactor_ui::pos_of;
use super::Workspace;
use crate::editor::{DiagSource, Editor};
use gpui::{Context, Entity, Window};
use i18n::{tr, trf};
use lint::{Diagnostic, Edit, Pos, Severity};
use run::envfile;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use syntax::env_names::{compose_uses, env_uses, is_system_variable, may_read_env, EnvUse};
use syntax::Lang;

/// The code of a name nothing reads.
const UNUSED: &str = "ENV-UNUSED";
/// A larger file is no source.
const MAX_FILE: usize = 2 << 20;

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Whether a file can name environment variables.
pub(crate) fn env_wanted(p: &Path) -> bool {
    envfile::is_env_file(p) || is_compose(p)
}

pub(super) fn is_compose(p: &Path) -> bool {
    run::devcontainer::is_compose_file(&file_name(p))
}

/// The variables a Compose file or a source reads.
pub(super) fn uses_in(path: &Path, text: &str) -> Vec<EnvUse> {
    if is_compose(path) {
        return compose_uses(text);
    }
    let Some(lang) = Lang::from_path(path).filter(|l| may_read_env(*l, text)) else { return Vec::new() };
    syntax::parse_full(lang, text, None).map(|t| env_uses(lang, &t, text)).unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Role {
    /// `NAME=value` of a `.env` file.
    Defined,
    Used,
    /// A field of a settings class, with what the class puts before its name.
    Field(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    path: PathBuf,
    line: usize,
    cols: Range<usize>,
    role: Role,
}

/// Every variable a text names, and where.
fn named(path: &Path, text: &str) -> Vec<(String, Place)> {
    let place = |line, cols, role| Place { path: path.into(), line, cols, role };
    if envfile::is_env_file(path) {
        return envfile::names(text).into_iter().map(|(n, line, cols, defined)| (n, place(line, cols, if defined { Role::Defined } else { Role::Used }))).collect();
    }
    uses_in(path, text)
        .into_iter()
        .map(|u| {
            let (a, z) = (pos_of(text, u.range.start), pos_of(text, u.range.end));
            (u.name, place(a.line, a.col..z.col, u.field.map_or(Role::Used, Role::Field)))
        })
        .collect()
}

/// The places of `name` in a text.
fn places_in(path: &Path, text: &str, name: &str) -> Vec<Place> {
    named(path, text)
        .into_iter()
        .filter(|(n, p)| if matches!(p.role, Role::Field(_)) { n.eq_ignore_ascii_case(name) } else { n == name })
        .map(|(_, p)| p)
        .collect()
}

/// What a settings field is called when its variable becomes `new`; None when the class's
/// prefix does not allow the name.
fn field_name(new: &str, prefix: &str) -> Option<String> {
    let own = new.get(prefix.len()..).filter(|o| !o.is_empty() && new[..prefix.len()].eq_ignore_ascii_case(prefix))?;
    (!own.starts_with(|c: char| c.is_ascii_digit() || c == '_')).then(|| own.to_ascii_lowercase())
}

/// Variables that programs the project starts read without its files saying so.
fn read_by_tools(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "AWS_", "AZURE_", "BUILDKIT_", "CELERY_", "COMPOSE_", "DJANGO_", "DOCKER_", "FLASK_", "GCP_", "GOOGLE_", "GUNICORN_", "MYSQL_", "NEXT_", "NODE_", "NPM_",
        "OTEL_", "PG", "PIP_", "POSTGRES_", "PYTEST_", "SENTRY_", "SSL_", "UV_", "UVICORN_",
    ];
    is_system_variable(name) || matches!(name, "HTTP_PROXY" | "HTTPS_PROXY" | "NO_PROXY" | "WEB_CONCURRENCY" | "PORT") || PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Files whose words count as a use of a variable: everything that is written by hand.
fn may_mention(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    if name.ends_with(".min.js") || name.contains("lock") {
        return false;
    }
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    matches!(name.as_str(), "makefile" | "justfile" | "procfile" | "jenkinsfile")
        || run::devcontainer::is_dockerfile(&name)
        || matches!(
            ext,
            "py" | "pyi" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" | "vue" | "svelte" | "yml" | "yaml" | "toml" | "ini" | "cfg" | "conf" | "sh" | "bash" | "ps1" | "bat" | "cmd"
                | "json" | "tf" | "html" | "j2" | "jinja" | "jinja2" | "template" | "service"
        )
}

/// Which of `wanted` (in capitals) the project's files name. A Compose file that hands a
/// whole `.env` file to a container (`env_file:`) names all of them.
fn mentioned(files: &[PathBuf], wanted: &HashSet<String>) -> HashSet<String> {
    let mut found = HashSet::new();
    for f in files {
        if found.len() == wanted.len() {
            break;
        }
        let Some(text) = search::read_text(f).filter(|t| t.len() <= MAX_FILE) else { continue };
        if is_compose(f) && text.lines().any(|l| l.trim_start().starts_with("env_file:")) {
            return wanted.clone();
        }
        for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| !w.is_empty()) {
            let word = word.to_ascii_uppercase();
            if wanted.contains(&word) {
                found.insert(word);
            }
        }
        // A prefix of a settings class is in no word of its own.
        if text.contains("env_prefix") {
            found.extend(uses_in(f, &text).into_iter().map(|u| u.name.to_ascii_uppercase()).filter(|n| wanted.contains(n)));
        }
    }
    found
}

/// A look at the project's files for names in them.
struct Look {
    root: PathBuf,
    at: Instant,
    wanted: HashSet<String>,
    found: HashSet<String>,
}

/// The last one.
static MENTIONED: Mutex<Option<Look>> = Mutex::new(None);
const FRESH: Duration = Duration::from_secs(30);

pub(super) fn forget_mentions() {
    if let Ok(mut m) = MENTIONED.lock() {
        *m = None;
    }
}

fn mentioned_cached(root: &Path, files: &[PathBuf], wanted: HashSet<String>) -> HashSet<String> {
    if let Ok(Some(l)) = MENTIONED.lock().as_deref() {
        if l.root == root && l.at.elapsed() < FRESH && wanted.is_subset(&l.wanted) {
            return l.found.clone();
        }
    }
    let found = mentioned(files, &wanted);
    if let Ok(mut m) = MENTIONED.lock() {
        *m = Some(Look { root: root.into(), at: Instant::now(), wanted, found: found.clone() });
    }
    found
}

/// The names of a `.env` text nothing in the project reads.
fn unused(path: &Path, text: &str, used: impl Fn(HashSet<String>) -> HashSet<String>) -> Vec<Diagnostic> {
    let names = envfile::names(text);
    let own: HashSet<&str> = names.iter().filter(|n| !n.3).map(|n| n.0.as_str()).collect();
    let asked: Vec<_> = names.iter().filter(|(n, .., defined)| *defined && !own.contains(n.as_str()) && !read_by_tools(n)).collect();
    if asked.is_empty() {
        return Vec::new();
    }
    let used = used(asked.iter().map(|n| n.0.to_ascii_uppercase()).collect());
    asked
        .into_iter()
        .filter(|(n, ..)| !used.contains(&n.to_ascii_uppercase()))
        .map(|(n, line, cols, _)| Diagnostic {
            file: path.into(),
            code: UNUSED.into(),
            message: trf("Nothing in the project reads '{name}'", &[("name", n)]),
            severity: Severity::Unused,
            start: Pos { line: *line, col: cols.start },
            end: Pos { line: *line, col: cols.end },
            fix: None,
            noqa_line: None,
        })
        .collect()
}

impl Workspace {
    fn env_sources(&self) -> Vec<PathBuf> {
        let Some(list) = &self.files else { return Vec::new() };
        list.files.iter().filter(|f| may_mention(f)).map(|f| list.root.join(f)).collect()
    }

    /// Part of the as-you-type check of a `.env` file.
    pub(super) fn env_unused_check(&mut self, ed: Entity<Editor>, path: PathBuf, version: u64, text: &str, cx: &mut Context<Self>) {
        let on = settings::env_names() && self.files.is_some();
        let (files, root, text) = (if on { self.env_sources() } else { Vec::new() }, self.root.clone(), text.to_string());
        let task = cx.background_executor().spawn(async move { if on { unused(&path, &text, |wanted| mentioned_cached(&root, &files, wanted)) } else { Vec::new() } });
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

    /// The variable at `at` (None: at the caret) of an editor.
    fn env_at(&self, ed: &Entity<Editor>, at: Option<usize>, cx: &gpui::App) -> Option<(String, Place)> {
        let e = ed.read(cx);
        let path = e.path.as_deref()?;
        let head = at.unwrap_or_else(|| e.buffer.primary().head).min(e.buffer.len_chars());
        let (line, col) = {
            let rope = e.buffer.rope();
            let line = rope.char_to_line(head);
            (line, head - rope.line_to_char(line))
        };
        if !env_wanted(path) && !lang_of(e).is_some_and(|l| may_read_env(l, &e.text_string())) {
            return None;
        }
        named(path, &e.text_string()).into_iter().find(|(_, p)| p.line == line && p.cols.start <= col && col <= p.cols.end)
    }

    /// Every place of a variable in the project, unsaved text of open files included.
    fn env_places(&self, name: &str, cx: &mut Context<Self>) -> gpui::Task<Vec<Place>> {
        let open: HashMap<PathBuf, String> = self.editors().filter_map(|e| Some((e.read(cx).path.clone()?, e.read(cx).text_string()))).collect();
        let mut files: Vec<PathBuf> = self.env_sources().into_iter().filter(|p| is_compose(p) || Lang::from_path(p).is_some()).collect();
        let names = self.env_names(cx);
        let name = name.to_string();
        cx.background_executor().spawn(async move {
            // `.env` files are mostly ignored by Git and in no list of the project's files.
            files.extend(names.await.files.iter().cloned());
            files.sort();
            files.dedup();
            let upper = name.to_ascii_uppercase();
            let mut out = Vec::new();
            for f in files {
                let Some(text) = open.get(&f).cloned().or_else(|| search::read_text(&f).map(|t| t.replace("\r\n", "\n"))) else { continue };
                if text.contains(&name) || (text.contains("BaseSettings") && f.extension().is_some_and(|e| e == "py") && !upper.is_empty()) {
                    out.extend(places_in(&f, &text, &name));
                }
            }
            out
        })
    }

    /// Alt+F7 on a variable's name; false when the caret is on none. The usages of a settings
    /// field are those of the field.
    pub(super) fn env_find_usages(&mut self, ed: &Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.env_at(ed, at, cx) {
            Some((name, p)) if !matches!(p.role, Role::Field(_)) => {
                self.env_show_usages(name, false, window, cx);
                true
            }
            _ => false,
        }
    }

    /// Ctrl+B in a `.env` file: on a name to where it is read, on `${NAME}` to its line.
    pub(super) fn env_file_goto(&mut self, ed: &Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !ed.read(cx).path.as_deref().is_some_and(envfile::is_env_file) {
            return false;
        }
        let Some((name, place)) = self.env_at(ed, at, cx) else { return false };
        if place.role == Role::Defined {
            self.env_show_usages(name, true, window, cx);
        } else {
            self.env_goto_defined(ed, name, None, window, cx);
        }
        true
    }

    fn env_show_usages(&mut self, name: String, go: bool, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.env_places(&name, cx);
        cx.spawn_in(window, async move |this, cx| {
            let places = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let shown: Vec<Place> = places.into_iter().filter(|p| !go || p.role != Role::Defined).collect();
                if !shown.iter().any(|p| p.role != Role::Defined) {
                    this.status = trf("No usages of '{name}' found", &[("name", &name)]);
                } else if let ([one], true) = (shown.as_slice(), go) {
                    this.navigate_to(NavPos { path: one.path.clone(), line: one.line, col: one.cols.start }, window, cx);
                } else {
                    let n = this.show_usages(trf("Usages of '{name}'", &[("name", &name)]), shown.into_iter().map(|p| (p.path, p.line, p.cols)).collect(), window, cx);
                    this.status = trf("{n} usage(s) of '{name}'", &[("n", &n.to_string()), ("name", &name)]);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shift+F6 on a variable's name; false when the caret is on none (or on a settings field
    /// that no `.env` file has).
    pub(super) fn env_start_rename(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> bool {
        self.nav.rename_env = false;
        let Some((name, place)) = self.env_at(ed, None, cx) else { return false };
        let name = match &place.role {
            Role::Field(_) => match super::env_ui::defined_as(&self.root, &name) {
                Some(n) => n,
                None => return false,
            },
            _ => name,
        };
        self.nav.rename_env = true;
        self.nav.rename_module = None;
        self.nav.rename = Some((place.path, Pos { line: place.line, col: place.cols.start }, name.clone()));
        self.open_popup(super::PopupKind::Rename);
        if let Some(p) = self.popup.as_mut() {
            p.query = name;
        }
        self.refresh_popup();
        true
    }

    /// The name was given: all places at once, or first shown in the Find window.
    pub(super) fn env_rename(&mut self, old: String, new: String, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !new.is_ascii() {
            self.status = tr("The name of an environment variable has letters, digits and _ only").into();
            return;
        }
        let (places, names) = (self.env_places(&old, cx), self.env_names(cx));
        cx.spawn_in(window, async move |this, cx| {
            let (places, names) = futures::join!(places, names);
            if names.defines(&new) {
                let _ = this.update(cx, |this, cx| {
                    this.show_toast(trf("Rename: '{name}' is already in a .env file", &[("name", &new)]), true, cx);
                });
                return;
            }
            let mut files: Vec<lsp::FileEdits> = Vec::new();
            let mut fields = Vec::new();
            for p in places {
                match &p.role {
                    Role::Field(prefix) => fields.push((field_name(&new, prefix), p)),
                    _ => files.push((p.path, vec![Edit { start: Pos { line: p.line, col: p.cols.start }, end: Pos { line: p.line, col: p.cols.end }, content: new.clone() }])),
                }
            }
            // A field has usages of its own, which its language server knows.
            for (name, p) in fields {
                let asked = this.update(cx, |this, cx| {
                    let name = name.ok_or_else(|| trf("Rename: the settings class in {file} does not read a variable of that name", &[("file", &this.rel(&p.path))]))?;
                    let at = Pos { line: p.line, col: p.cols.start };
                    this.rename_at(&p.path, at, &name, cx)
                        .ok_or_else(|| tr("Rename: a settings class reads the variable, and its field is renamed by ty, which is not running").to_string())
                });
                let edits = match asked {
                    Ok(Ok(f)) => f.await.map_err(|e| format!("ty: {e}")),
                    Ok(Err(e)) => Err(e),
                    Err(_) => return,
                };
                match edits {
                    Ok(e) => files.extend(e),
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| this.show_toast(e, true, cx));
                        return;
                    }
                }
            }
            let files = lsp::merge_file_edits(files);
            let _ = this.update_in(cx, |this, window, cx| {
                if files.is_empty() {
                    this.status = tr("Nothing to rename").into();
                } else {
                    this.finish_rename(files, old.clone(), new, preview, window, cx);
                    // The configurations are not text of the project: say it instead.
                    if let Some(c) = names.configuration_of(&old) {
                        this.show_toast(trf("The run configuration '{config}' sets '{name}' too: rename it there", &[("config", c), ("name", &old)]), false, cx);
                    }
                }
                forget_mentions();
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_of_a_name() {
        let show = |f: &str, text: &str, name: &str| places_in(Path::new(f), text, name).into_iter().map(|p| (p.line, p.cols.start, p.role)).collect::<Vec<_>>();
        assert_eq!(show(".env", "# A=\nA=1\nB=${A}\n", "A"), [(1, 0, Role::Defined), (2, 4, Role::Used)]);
        assert_eq!(show("compose.yaml", "x: ${A}\ny: ${AB}\n", "A"), [(0, 5, Role::Used)]);
        assert_eq!(show("a.py", "import os\nї = os.getenv('A')\n", "A"), [(1, 15, Role::Used)]);
        let s = "class S(BaseSettings):\n    db: str\n    model_config = C(env_prefix='APP_')\n";
        assert_eq!(show("s.py", s, "APP_DB"), [(1, 4, Role::Field("APP_".into()))]);
        assert!(show("a.txt", "A", "A").is_empty() && show("a.py", "", "A").is_empty());
    }

    #[test]
    fn names_of_fields() {
        assert_eq!(field_name("APP_DB_URL", "app_").as_deref(), Some("db_url"));
        assert_eq!(field_name("DB", "").as_deref(), Some("db"));
        for (new, prefix) in [("DB", "APP_"), ("APP_", "APP_"), ("APP_1", "APP_"), ("X", "ї")] {
            assert_eq!(field_name(new, prefix), None, "{new}");
        }
    }

    #[test]
    fn unused_names() {
        let dir = std::env::temp_dir().join(format!("litebrisk-env-unused-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = |n: &str, t: &str| {
            std::fs::write(dir.join(n), t).unwrap();
            dir.join(n)
        };
        let files = [
            f("a.py", "os.getenv('USED')\nclass S(BaseSettings):\n    x: int\n    class Config:\n        env_prefix = 'P_'\n"),
            f("b.sh", "echo $SHELL_ONE\n"),
        ];
        let text = "USED=1\nshell_one=2\nP_X=3\nNOT=${INNER}\nINNER=1\nPOSTGRES_DB=x\nPATH=1\n";
        let names = |files: &[PathBuf]| unused(Path::new(".env"), text, |w| mentioned(files, &w)).into_iter().map(|d| (d.start.line, d.end.col)).collect::<Vec<_>>();
        assert_eq!(names(&files), [(3, 3)]);
        assert!(names(&[f("compose.yml", "services:\n  a:\n    env_file: .env\n")]).is_empty());
        assert!(unused(Path::new(".env"), "", |_| unreachable!()).is_empty());
        assert!(may_mention("a/b/Dockerfile") && may_mention("x.PY") && !may_mention("package-lock.json") && !may_mention("a.png"));
    }
}
